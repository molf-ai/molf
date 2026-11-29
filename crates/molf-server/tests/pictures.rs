//! Pictures in a terminal, from the program that draws one to the client
//! that holds its pixels (D363): the placement comes with the screen, the
//! pixels are asked for in pieces, and a picture that went meanwhile is
//! answered "gone".
#![cfg(unix)]

mod common;

use std::time::Instant;

use common::*;
use molf_client::{
    ScreenReplica,
    images::{Fetched, ImageStore, Look, Rank, Wanted},
};
use molf_proto::*;
use serde_json::json;

const CELL: CellPixels = CellPixels(10, 20);

/// The minimal encoder a test needs; the engine's decoder is the one under
/// test.
fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// `width` by `height` pixels of RGBA that differ from one another and
/// from those of another `seed`: a byte in the wrong place shows.
fn pixels(width: usize, height: usize, seed: usize) -> Vec<u8> {
    (0..width * height * 4).map(|i| ((i * 7 + seed * 13) % 251) as u8).collect()
}

/// The `printf` that draws `pixels` as picture `id`, over `cols` by `rows`
/// cells where the cursor stands.
fn draws(id: u32, width: usize, height: usize, cols: u32, rows: u32, pixels: &[u8]) -> String {
    format!("printf '\\033_Ga=T,f=32,s={width},v={height},i={id},c={cols},r={rows},q=2;{}\\033\\\\'", base64(pixels))
}

fn attach(peer: &Peer, session: SessionId) -> ScreenReplica {
    let call =
        Call::Attach { session, cols: 80, rows: 24, interval_ms: None, observer: false, overscan: 0, cell: Some(CELL) };
    let CallResult::Screen { screen } = peer.call(call) else { panic!("attach") };
    let mut replica = ScreenReplica::default();
    replica.apply(&screen).unwrap();
    replica
}

/// Folds screens into the replica until its pictures are what `done`
/// waits for.
fn wait_pictures(
    peer: &Peer,
    session: SessionId,
    replica: &mut ScreenReplica,
    done: impl Fn(&[Placement]) -> bool,
) -> Vec<Placement> {
    let deadline = Instant::now() + WAIT;
    while !done(&replica.screen.images) {
        assert!(Instant::now() < deadline, "the pictures never came to be that: {:?}", replica.screen.images);
        let delta = peer.wait_for(|update| match update {
            Update::Screen { delta } if delta.session == session => Some(delta.clone()),
            _ => None,
        });
        if let Some(delta) = delta {
            replica.apply(&delta).expect("no gaps on one connection");
        }
    }
    replica.screen.images.clone()
}

/// Fetches picture `image` the way a client does — `ImageStore` says what
/// to ask, every asked piece is on the wire before the first is awaited —
/// and how many pieces it took.
fn fetch(peer: &Peer, session: SessionId, image: u64) -> (Result<Fetched, String>, usize) {
    let mut store: ImageStore<(), ()> = ImageStore::new(0);
    store.show([Wanted { origin: (), session, image, rank: Rank::OnView, set: 1 }], Instant::now());
    let mut pieces = 0;
    loop {
        let asked: Vec<_> = std::iter::from_fn(|| store.ask())
            .map(|ask| {
                pieces += usize::from(matches!(ask.call, Call::ImageChunk { .. }));
                (ask.tag, peer.client.request(ask.call))
            })
            .collect();
        if asked.is_empty() {
            break;
        }
        for (tag, answer) in asked {
            store.answered((), tag, futures::executor::block_on(answer).expect("an answer"));
        }
    }
    let fetched = store.take_fetched().pop().map(|(_, _, fetched)| fetched);
    let result = fetched.ok_or_else(|| match store.get((), image) {
        Look::Gone => "gone".to_string(),
        other => format!("{other:?}"),
    });
    (result, pieces)
}

fn decode(png: &[u8]) -> (png::ColorType, Vec<u8>) {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
    let mut out = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut out).unwrap();
    (frame.color_type, out)
}

/// The whole road, for a window on the daemon's machine: the program
/// writes the picture, the screen names it on the rows it stands on, and
/// its pixels come in pieces, byte for byte the engine's.
#[test]
fn a_picture_a_program_drew_reaches_a_window_byte_for_byte() {
    let daemon = start();
    let here = connect(&daemon);
    // 100 by 60: 24 000 bytes, two pieces.
    let sent = pixels(100, 60, 1);
    let script = format!("printf 'one\\n'; {}; printf '\\ndone>'; sleep 30", draws(1, 100, 60, 6, 3, &sent));
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &["-c", &script]);
    let mut replica = attach(&here, session.id);
    let placed = wait_pictures(&here, session.id, &mut replica, |images| !images.is_empty());
    let [placed] = placed.as_slice() else { panic!("one picture: {placed:?}") };
    assert_eq!((placed.row, placed.col, placed.cols, placed.rows), (1, 0, 6, 3));
    assert_eq!((placed.size, placed.offset, placed.cell), ((60, 60), (0, 0), CELL), "in the cell this window named");
    assert_eq!(placed.source, (0, 0, 100, 60));

    let (fetched, pieces) = fetch(&here, session.id, placed.image);
    let fetched = fetched.expect("the picture");
    assert_eq!((fetched.width, fetched.height, fetched.format), (100, 60, ImageFormat::Rgba));
    assert_eq!(fetched.bytes, sent, "the engine's own bytes");
    assert_eq!(pieces, 2);

    // Nothing was remembered of that: asked again, answered again.
    assert_eq!(fetch(&here, session.id, placed.image).0.map(|fetched| fetched.bytes), Ok(sent));
}

/// A window on another machine gets the same picture as PNG — smaller on
/// the link, the same pixels once unpacked — and a second one asking is
/// answered with the same bytes.
#[test]
fn a_window_afar_gets_the_picture_as_png() {
    let daemon = start();
    let here = connect(&daemon);
    // Flat colour: what compresses, as a screenshot's background does.
    let sent: Vec<u8> = [40u8, 90, 200, 255].repeat(200 * 100);
    let script = format!("{}; printf '\\ndone>'; sleep 30", draws(1, 200, 100, 4, 2, &sent));
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &["-c", &script]);
    let afar = connect_afar(&daemon);
    let mut replica = attach(&afar, session.id);
    let image = wait_pictures(&afar, session.id, &mut replica, |images| !images.is_empty())[0].image;

    let fetched = fetch(&afar, session.id, image).0.expect("the picture");
    assert_eq!((fetched.width, fetched.height, fetched.format), (200, 100, ImageFormat::Png));
    assert!(fetched.bytes.len() * 5 < sent.len(), "{} bytes of PNG for {}", fetched.bytes.len(), sent.len());
    assert_eq!(decode(&fetched.bytes), (png::ColorType::Rgba, sent.clone()));

    let other = connect_afar(&daemon);
    attach(&other, session.id);
    assert_eq!(fetch(&other, session.id, image).0.map(|fetched| fetched.bytes), Ok(fetched.bytes));
    // And the window here still gets the bytes as they are.
    let mut near = attach(&here, session.id);
    wait_pictures(&here, session.id, &mut near, |images| !images.is_empty());
    assert_eq!(
        fetch(&here, session.id, image).0.map(|fetched| (fetched.format, fetched.bytes)),
        Ok((ImageFormat::Rgba, sent))
    );
}

/// A picture sent again is another picture: the screen names the new key,
/// and the old one — asked for a moment late, whole or by the piece — is
/// answered "gone", here and afar, not with the new pixels and not with an
/// error. Deleted, the screen names nothing.
#[test]
fn a_picture_replaced_or_deleted_is_gone() {
    let daemon = start();
    let here = connect(&daemon);
    let afar = connect_afar(&daemon);
    let (first, second) = (pixels(8, 8, 1), pixels(8, 8, 2));
    let script = format!(
        "{}; read line; printf '\\033[H'; {}; read line; printf '\\033_Ga=d,d=I,i=1,q=2\\033\\\\'; sleep 30",
        draws(1, 8, 8, 2, 1, &first),
        draws(1, 8, 8, 2, 1, &second)
    );
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &["-c", &script]);
    let mut replica = attach(&here, session.id);
    let mut far = attach(&afar, session.id);
    let old = wait_pictures(&here, session.id, &mut replica, |images| !images.is_empty())[0].image;
    wait_pictures(&afar, session.id, &mut far, |images| !images.is_empty());
    assert_eq!(fetch(&here, session.id, old).0.map(|fetched| fetched.bytes), Ok(first));
    // Afar it is made into PNG, and kept: the more reason to forget it.
    assert!(fetch(&afar, session.id, old).0.is_ok());

    here.type_line(&session, "");
    let new = wait_pictures(&here, session.id, &mut replica, |images| images.iter().any(|image| image.image != old));
    let [new] = new.as_slice() else { panic!("the new one alone: {new:?}") };
    assert!(new.image > old);
    for peer in [&here, &afar] {
        assert_eq!(fetch(peer, session.id, old).0, Err("gone".to_string()));
        let piece = peer.call(Call::ImageChunk { session: session.id, image: old, offset: 0, len: 16 });
        assert!(matches!(piece, CallResult::ImageGone), "{piece:?}");
    }
    assert_eq!(fetch(&here, session.id, new.image).0.map(|fetched| fetched.bytes), Ok(second));

    here.type_line(&session, "");
    wait_pictures(&here, session.id, &mut replica, |images| images.is_empty());
    assert_eq!(fetch(&here, session.id, new.image).0, Err("gone".to_string()));
}

/// A full-screen program that comes and goes — a pager, a fuzzy finder —
/// takes the screen's pictures off for as long as it runs and no longer.
/// A window afar that had begun a picture before goes on with it after:
/// the PNG was dropped with the screen that did not have the picture, and
/// is made again for the next piece — the same bytes, so what the client
/// already has of it still fits. The picture was never "gone".
#[test]
fn a_full_screen_program_that_came_and_went_does_not_lose_a_picture_half_fetched() {
    let daemon = start();
    let here = connect(&daemon);
    let afar = connect_afar(&daemon);
    let sent = pixels(100, 60, 3);
    let script = format!(
        "{}; read line; printf '\\033[?1049h'; read line; printf '\\033[?1049l'; sleep 30",
        draws(1, 100, 60, 6, 3, &sent)
    );
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &["-c", &script]);
    let mut replica = attach(&afar, session.id);
    let image = wait_pictures(&afar, session.id, &mut replica, |images| !images.is_empty())[0].image;
    let CallResult::ImageBegun { size, format: ImageFormat::Png, .. } =
        afar.call(Call::ImageBegin { session: session.id, image })
    else {
        panic!("begun")
    };
    let piece =
        |offset: u64, len: u64| afar.call(Call::ImageChunk { session: session.id, image, offset, len: len as u32 });
    let CallResult::ImageChunk { data: mut png } = piece(0, 100) else { panic!("the first piece") };

    afar.type_line(&session, "");
    wait_pictures(&afar, session.id, &mut replica, |images| images.is_empty());
    // While the other screen is on view the picture cannot be read, and
    // the daemon says so — and, having said so, tells the pictures anew.
    assert!(matches!(piece(100, 100), CallResult::ImageGone));
    let told = afar.wait_for(|update| match update {
        Update::Screen { delta } if delta.session == session.id && delta.images.is_some() => Some(delta.clone()),
        _ => None,
    });
    let told = told.expect("the set again, though nothing in it moved");
    assert_eq!(told.images, Some(Vec::new()));
    assert!(told.rows.is_empty(), "and nothing else");
    replica.apply(&told).expect("no gaps on one connection");

    afar.type_line(&session, "");
    let back = wait_pictures(&afar, session.id, &mut replica, |images| !images.is_empty());
    assert_eq!(back[0].image, image, "the same picture under the same key");
    let CallResult::ImageChunk { data } = piece(100, size - 100) else { panic!("the rest, not gone") };
    png.extend(data);
    assert_eq!(decode(&png), (png::ColorType::Rgba, sent), "one PNG from two makings");
}

/// What is asked for is checked: a session that is not there is an error,
/// a piece past the picture's end or of no length is not a piece.
#[test]
fn a_request_that_names_nothing_is_refused() {
    let daemon = start();
    let here = connect(&daemon);
    let script = format!("{}; sleep 30", draws(1, 4, 4, 1, 1, &pixels(4, 4, 1)));
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &["-c", &script]);
    let mut replica = attach(&here, session.id);
    let image = wait_pictures(&here, session.id, &mut replica, |images| !images.is_empty())[0].image;

    let nowhere = here.error(Call::ImageBegin { session: SessionId(u64::MAX), image });
    assert_eq!(nowhere.code, ErrorCode::NoSuchSession);
    let piece = |offset, len| here.call(Call::ImageChunk { session: session.id, image, offset, len });
    assert!(matches!(piece(0, 64), CallResult::ImageChunk { data } if data.len() == 64));
    assert!(matches!(piece(60, 8), CallResult::Error(_)), "past its end: no such bytes, and not a picture gone");
    assert!(matches!(piece(0, 0), CallResult::Error(_)));
    assert!(matches!(piece(0, u32::MAX), CallResult::Error(_)));
}

/// `terminal.images.enabled` is live: turned off while a picture is on a
/// screen, the picture goes from it, and the next program to draw is not
/// answered; turned on again, pictures are drawn again.
#[test]
fn turning_pictures_off_takes_them_off_running_sessions() {
    let daemon = start();
    let here = connect(&daemon);
    let draw = draws(1, 4, 4, 1, 1, &pixels(4, 4, 1));
    let script = format!("{draw}; while read line; do {draw}; done");
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &["-c", &script]);
    let mut replica = attach(&here, session.id);
    let image = wait_pictures(&here, session.id, &mut replica, |images| !images.is_empty())[0].image;

    let enabled = |on: bool| SettingEdit {
        path: ["terminal", "images", "enabled"].map(str::to_string).to_vec(),
        value: Some(json!(on)),
    };
    here.ok(Call::EditDaemonSettings { edits: vec![enabled(false)] });
    wait_pictures(&here, session.id, &mut replica, |images| images.is_empty());
    assert_eq!(fetch(&here, session.id, image).0, Err("gone".to_string()));
    // Drawn into a terminal that takes no pictures: nothing comes of it.
    here.type_line(&session, "");
    here.settle(session.id, &mut replica);
    assert!(replica.screen.images.is_empty());

    here.ok(Call::EditDaemonSettings { edits: vec![enabled(true)] });
    here.type_line(&session, "");
    wait_pictures(&here, session.id, &mut replica, |images| !images.is_empty());
}
