//! A plugin that hangs on purpose. Supervision is only real if something is
//! there to be stopped.

use molf_sdk::{plugin, At, Event, Plugin, Space, Ui};

struct Hang;

impl Plugin for Hang {
    fn new() -> Self {
        Hang
    }

    fn on(&mut self, _event: Event) {
        // A tight loop with no host call in it: nothing to interrupt except the
        // guest itself.
        loop {
            std::hint::spin_loop();
        }
    }

    fn view(&self, ui: &mut Ui) -> At {
        let t = ui.text("never drawn");
        ui.column(Space::None, [t])
    }
}

plugin!(Hang);
