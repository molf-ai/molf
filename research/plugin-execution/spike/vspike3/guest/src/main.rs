wit_bindgen::generate!({ path: "../wit", world: "plugin" });
use crate::molf::spike3::{mailbox, proc};

fn main() {
    println!("guest: up");
    let chans = mailbox::channels();
    println!("guest: channels = {chans:?}");
    let id = proc::spawn(&proc::SpawnSpec { program: "ls".into(), args: vec!["-l".into()] });
    println!("guest: spawned id={id}");
    match mailbox::recv() {
        Ok(d) => {
            println!("guest: delivery channel={} seq={}", d.channel, d.seq);
            match proc::take_event() {
                Some(proc::ProcEvent::Started(p)) => println!("guest: proc started pid={p}"),
                Some(proc::ProcEvent::Exited(c)) => println!("guest: proc exited code={c}"),
                None => println!("guest: no event on that channel (LOUD SDK BUG)"),
            }
        }
        Err(c) => println!("guest: mailbox closed ({c})"),
    }
    println!("guest: done");
}
