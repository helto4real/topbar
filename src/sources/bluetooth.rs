//! Bluetooth genom BlueZ på systembussen. BlueZ säger till när något ändras.

use super::Changes;
use crate::state::{Bluetooth, Update};
use calloop::channel::Sender;
use std::{collections::HashMap, thread, time::Duration};
use zbus::{
    MatchRule, Message,
    blocking::{Connection, MessageIterator, fdo::ObjectManagerProxy},
    fdo::ManagedObjects,
    message::Type,
    zvariant::Value,
};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const RETRY: Duration = Duration::from_secs(5);

pub fn run(updates: &Sender<Update>) {
    let mut changes = Changes::new();
    loop {
        match watch(updates, &mut changes) {
            Ok(()) => return,
            Err(e) => eprintln!("topbar: tappade kontakten med systembussen: {e}"),
        }
        if !changes.send(updates, Bluetooth::NoController, Update::Bluetooth) {
            return;
        }
        thread::sleep(RETRY);
    }
}

/// `Ok` när baren är borta, annars felet som avbröt.
fn watch(updates: &Sender<Update>, changes: &mut Changes<Bluetooth>) -> zbus::Result<()> {
    // Två anslutningar: en skur av signaler får aldrig stå i vägen för svaret på en fråga.
    // Lyssna först och läs sedan, annars kan en ändring falla mellan stolarna.
    let events = Connection::system()?;
    let from_bluez = MatchRule::builder().msg_type(Type::Signal).sender(BLUEZ)?.build();
    let restarted = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, BLUEZ)?
        .build();
    let dbus = zbus::blocking::fdo::DBusProxy::new(&events)?;
    dbus.add_match_rule(from_bluez)?;
    dbus.add_match_rule(restarted)?;
    let messages = MessageIterator::from(events);

    let questions = Connection::system()?;
    let objects = ObjectManagerProxy::new(&questions, BLUEZ, "/")?;
    let read = || objects.get_managed_objects().map_or(Bluetooth::NoController, |all| status(&all));
    if !changes.send(updates, read(), Update::Bluetooth) {
        return Ok(());
    }
    for message in messages {
        if matters(&message?) && !changes.send(updates, read(), Update::Bluetooth) {
            return Ok(());
        }
    }
    Err(zbus::Error::InputOutput(std::sync::Arc::new(std::io::ErrorKind::UnexpectedEof.into())))
}

/// Under en sökning strömmar det in signalstyrkor. De ändrar ingenting här.
fn matters(message: &Message) -> bool {
    let header = message.header();
    match header.member().map(|member| member.as_str()) {
        Some("InterfacesAdded" | "InterfacesRemoved" | "NameOwnerChanged") => true,
        Some("PropertiesChanged") => {
            let body = message.body();
            let Ok((interface, changed, _)) =
                body.deserialize::<(&str, HashMap<&str, Value<'_>>, Vec<&str>)>()
            else {
                return false;
            };
            (interface == ADAPTER && changed.contains_key("Powered"))
                || (interface == DEVICE && changed.contains_key("Connected"))
        }
        _ => false,
    }
}

fn status(objects: &ManagedObjects) -> Bluetooth {
    // Läser en ja/nej-egenskap på alla objekt av en sort.
    let flags = |wanted: &str, property: &str| -> Vec<bool> {
        objects
            .values()
            .flat_map(|interfaces| interfaces.iter())
            .filter(|(interface, _)| interface.as_str() == wanted)
            .map(|(_, properties)| {
                properties.get(property).is_some_and(|value| bool::try_from(value).unwrap_or(false))
            })
            .collect()
    };
    let adapters = flags(ADAPTER, "Powered");
    if adapters.is_empty() {
        Bluetooth::NoController
    } else if !adapters.contains(&true) {
        Bluetooth::Off
    } else if flags(DEVICE, "Connected").contains(&true) {
        Bluetooth::Connected
    } else {
        Bluetooth::Disconnected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::{names::OwnedInterfaceName, zvariant::OwnedObjectPath, zvariant::OwnedValue};

    fn objects(list: &[(&str, &'static str, &str, bool)]) -> ManagedObjects {
        let mut all = ManagedObjects::new();
        for &(path, interface, property, value) in list {
            let name = OwnedInterfaceName::try_from(interface).unwrap();
            let properties = HashMap::from([(property.to_owned(), OwnedValue::from(value))]);
            all.entry(OwnedObjectPath::try_from(path).unwrap()).or_default().insert(name, properties);
        }
        all
    }

    #[test]
    fn follows_adapter_and_devices() {
        let on = ("/org/bluez/hci0", ADAPTER, "Powered", true);
        let off = ("/org/bluez/hci0", ADAPTER, "Powered", false);
        let device = |connected| ("/org/bluez/hci0/dev_1", DEVICE, "Connected", connected);
        assert_eq!(status(&objects(&[])), Bluetooth::NoController);
        assert_eq!(status(&objects(&[off, device(false)])), Bluetooth::Off);
        assert_eq!(status(&objects(&[on, device(false)])), Bluetooth::Disconnected);
        assert_eq!(status(&objects(&[on, device(true)])), Bluetooth::Connected);
    }
}
