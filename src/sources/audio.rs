//! Volymen på standardutgången, från PipeWire genom dess PulseAudio-gränssnitt.
//! Servern säger till när något ändras, så ingen behöver fråga.

use super::Changes;
use crate::state::{Audio, Update};
use calloop::channel::Sender;
use libpulse_binding::{
    callbacks::ListResult,
    context::{
        Context, FlagSet, State,
        introspect::SinkInfo,
        subscribe::{Facility, InterestMaskSet},
    },
    mainloop::standard::{IterateResult, Mainloop},
    volume::Volume,
};
use std::{cell::RefCell, rc::Rc, thread, time::Duration};

const RETRY: Duration = Duration::from_secs(2);

/// Det senaste svaret från servern. `None` tills det har kommit ett nytt.
type Answer = Rc<RefCell<Option<Option<Audio>>>>;

pub fn run(updates: Sender<Update>) {
    let mut changes = Changes::new();
    loop {
        if watch(&updates, &mut changes).is_none() || !changes.send(&updates, None, Update::Audio) {
            return;
        }
        // Ljudservern startas om ibland. Då börjar vi om från början.
        thread::sleep(RETRY);
    }
}

/// `Some` när anslutningen bröts, `None` när baren är borta.
fn watch(updates: &Sender<Update>, changes: &mut Changes<Option<Audio>>) -> Option<()> {
    let Some(mut mainloop) = Mainloop::new() else { return Some(()) };
    let Some(mut context) = Context::new(&mainloop, "topbar") else { return Some(()) };
    if context.connect(None, FlagSet::NOAUTOSPAWN, None).is_err() {
        return Some(());
    }
    // Sätts av prenumerationen: något har ändrats och ska läsas om.
    let stale = Rc::new(RefCell::new(false));
    let answer: Answer = Rc::default();
    let mut subscribed = false;
    loop {
        if !matches!(mainloop.iterate(true), IterateResult::Success(_)) {
            return Some(());
        }
        match context.get_state() {
            State::Failed | State::Terminated => return Some(()),
            State::Ready if !subscribed => {
                subscribed = true;
                let stale = Rc::clone(&stale);
                context.set_subscribe_callback(Some(Box::new(move |facility, _, _| {
                    if matches!(facility, Some(Facility::Sink | Facility::Server)) {
                        *stale.borrow_mut() = true;
                    }
                })));
                context.subscribe(InterestMaskSet::SINK | InterestMaskSet::SERVER, |_| {});
                ask(&context, &answer);
            }
            _ => {}
        }
        if stale.replace(false) {
            ask(&context, &answer);
        }
        let fresh = answer.borrow_mut().take();
        if let Some(audio) = fresh
            && !changes.send(updates, audio, Update::Audio)
        {
            return None;
        }
    }
}

fn ask(context: &Context, answer: &Answer) {
    let answer = Rc::clone(answer);
    // PipeWire och PulseAudio förstår båda det här namnet som "standardutgången just nu".
    context.introspect().get_sink_info_by_name("@DEFAULT_SINK@", move |result| match result {
        ListResult::Item(sink) => *answer.borrow_mut() = Some(Some(read(sink))),
        ListResult::Error => *answer.borrow_mut() = Some(None),
        ListResult::End => {}
    });
}

fn read(sink: &SinkInfo) -> Audio {
    Audio {
        percent: percent(sink.volume.avg()),
        muted: sink.mute,
        bluetooth: sink.proplist.get_str("device.api").as_deref() == Some("bluez5"),
    }
}

fn percent(volume: Volume) -> u32 {
    let normal = u64::from(Volume::NORMAL.0);
    ((u64::from(volume.0) * 200 + normal) / (normal * 2)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_rounds_to_nearest_percent() {
        assert_eq!(percent(Volume(0)), 0);
        assert_eq!(percent(Volume::NORMAL), 100);
        assert_eq!(percent(Volume(Volume::NORMAL.0 * 54 / 100)), 54);
        assert_eq!(percent(Volume(Volume::NORMAL.0 / 2 * 3)), 150);
    }
}
