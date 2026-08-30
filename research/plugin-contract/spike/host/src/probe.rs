//! The responsiveness probe.
//!
//! It lives **outside** the delivery path: it sends actions and reads the
//! timestamps the pipeline takes on its own. The previous self-check was built
//! into the path being measured and therefore only worked while delivery was
//! slow — an instrument that measures itself shows something other than what
//! is happening.

use std::time::Duration;

use gpui::{App, Entity};
use molf_contract::Event;

use crate::plugin_model::PluginModel;

const ROUNDS: usize = 20;
const PAUSE: Duration = Duration::from_millis(700);

pub fn start(model: Entity<PluginModel>, cx: &mut App) {
    cx.spawn(async move |cx| {
        for round in 0..ROUNDS {
            cx.background_executor().timer(PAUSE).await;
            model.update(cx, |model, _| {
                model.emit(Event::Action { id: "refresh".into(), inputs: vec![] })
            });
            // Give the round trip time to finish and read what the pipeline
            // recorded.
            cx.background_executor().timer(Duration::from_millis(200)).await;
            model.update(cx, |model, _| {
                if let Some(trip) = model.metrics().last() {
                    println!("{}: {}", round + 1, trip.describe());
                }
            });
        }
        println!("probe finished");
    })
    .detach();
}
