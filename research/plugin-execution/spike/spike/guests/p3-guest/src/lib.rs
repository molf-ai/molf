wit_bindgen::generate!({ path: "../../wit-p3", world: "plug" });

use wasip3::http::client;
use wasip3::http::types::{Fields, Method, Request, Scheme};
use wasip3::wit_future;

struct Plug;

impl Guest for Plug {
    async fn fetch(url: String) -> String {
        let (scheme, rest) = match url.split_once("://") {
            Some(("https", r)) => (Scheme::Https, r),
            Some(("http", r)) => (Scheme::Http, r),
            _ => return "bad url".into(),
        };
        let (authority, path) = match rest.split_once('/') {
            Some((a, p)) => (a.to_string(), format!("/{p}")),
            None => (rest.to_string(), "/".to_string()),
        };

        // The request carries no body: an empty trailers future is all it needs.
        let (_trailers_tx, trailers_rx) = wit_future::new(|| Ok(None));
        let (req, _body_done) = Request::new(Fields::new(), None, trailers_rx, None);
        req.set_method(&Method::Get).unwrap();
        req.set_scheme(Some(&scheme)).unwrap();
        req.set_authority(Some(&authority)).unwrap();
        req.set_path_with_query(Some(&path)).unwrap();

        match client::send(req).await {
            Ok(resp) => {
                let status = resp.get_status_code();
                let (_res_tx, res_rx) = wit_future::new(|| Ok(()));
                let (body, _trailers) = wasip3::http::types::Response::consume_body(resp, res_rx);
                let bytes = body.collect().await;
                format!("status={status} body_bytes={}", bytes.len())
            }
            Err(e) => format!("ERR {e:?}"),
        }
    }

    async fn ping() -> u64 {
        7
    }
}

export!(Plug);
