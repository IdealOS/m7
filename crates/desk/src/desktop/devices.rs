//! Keyboards with a keymap profile of their own, and macro pads, whose buttons ask
//! for actions themselves. What each device is for is the user's to say, in
//! Settings ([`protocol::pad`]).

use std::collections::BTreeMap;

use protocol::pad::{BASE_LAYER, DeviceKeys, PadStep};
use protocol::scene::{ActionBy, ActionDone, DeviceEvent, InputDevice, WatchDevicesParams};

use super::*;

/// What a setting that holds one device's keys starts with, before its id.
pub const DEVICE_PREFIX: &str = "input.devices/";

/// A device the backend found: its number there, and what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connected {
    pub number: u32,
    pub id: String,
    pub name: String,
}

#[derive(Default)]
pub(super) struct Devices {
    connected: Vec<Connected>,
    /// What the user set, by device id.
    keys: BTreeMap<String, DeviceKeys>,
    /// The layer each pad is in, if it isn't the base one.
    layers: BTreeMap<String, String>,
    /// The id of the keyboard last typed on.
    typed_on: Option<String>,
    /// A `watch_devices` of Settings': the request, and its window.
    watching: Option<(u64, u64)>,
}

impl Devices {
    /// The profile that the keyboard last typed on has for itself.
    pub fn profile(&self) -> Option<&str> {
        self.keys.get(self.typed_on.as_ref()?)?.profile.as_deref()
    }

    fn id_of(&self, number: u32) -> Option<String> {
        self.connected.iter().find(|c| c.number == number).map(|c| c.id.clone())
    }
}

impl Desktop {
    /// The keyboards and pads plugged in now, from the backend.
    pub fn set_devices(&mut self, connected: Vec<Connected>) -> Vec<Out> {
        self.devices.connected = connected;
        self.tell_devices();
        self.drain()
    }

    /// The numbers of the devices that are macro pads: the backend sends their keys
    /// as [`Input::PadButton`], and they type nothing.
    pub fn pads(&self) -> Vec<u32> {
        let d = &self.devices;
        let pad = |c: &&Connected| d.keys.get(&c.id).is_some_and(|k| k.pad.is_some());
        d.connected.iter().filter(pad).map(|c| c.number).collect()
    }

    /// Take what the user set for each device, in place of what was.
    pub(super) fn take_device_keys(&mut self, keys: BTreeMap<String, DeviceKeys>) {
        let d = &mut self.devices;
        d.layers.retain(|id, layer| {
            keys.get(id).and_then(|k| k.pad.as_ref()).is_some_and(|p| p.has_layer(layer))
        });
        d.keys = keys;
        self.apply_keymap();
    }

    /// The keys that follow are typed on device `number`, which may have a profile
    /// of its own.
    pub(super) fn typing_on(&mut self, number: u32) {
        let id = self.devices.id_of(number);
        if id != self.devices.typed_on {
            let before = self.devices.profile().map(str::to_owned);
            self.devices.typed_on = id;
            if self.devices.profile() != before.as_deref() {
                self.apply_keymap();
            }
        }
    }

    /// Button `code` of the pad with the backend's `number` was pressed.
    pub(super) fn pad_pressed(&mut self, number: u32, code: u32) -> Effect {
        let mut effect = Effect::default();
        if let Some(id) = self.devices.id_of(number) {
            self.pad_button(&id, code, &mut effect);
        }
        effect
    }

    /// Button `code` of pad `device` was pressed: do what it's for, in order, and
    /// say what became of each action, with the windows it asked to close. While
    /// Settings shows the pad and is on top, it's told instead.
    pub(super) fn pad_button(
        &mut self,
        device: &str,
        code: u32,
        effect: &mut Effect,
    ) -> Vec<(ActionDone, Vec<u64>)> {
        if self.show_press(device, code) {
            return Vec::new();
        }
        let app = self.top_app();
        let layer = self.devices.layers.get(device).map_or(BASE_LAYER, String::as_str);
        let pad = self.devices.keys.get(device).and_then(|k| k.pad.as_ref());
        let Some(steps) = pad.and_then(|p| p.steps(layer, app.as_deref(), code)).cloned() else {
            log::info!("pads: button {code} of {device} does nothing here");
            return Vec::new();
        };
        let mut done = Vec::new();
        for step in steps {
            match step {
                PadStep::Layer(layer) => self.switch_layer(device, &layer),
                PadStep::Action(action) => {
                    self.relayout();
                    let acted = self.act(&action);
                    if acted.effect != Effect::default() {
                        *effect = acted.effect;
                    }
                    let by = acted.by.map_or(ActionBy::None, ActionBy::from);
                    done.push((ActionDone { action: action.to_string(), by, close: None }, acted.closing));
                }
            }
        }
        done
    }

    fn switch_layer(&mut self, device: &str, layer: &str) {
        let Some(keys) = self.devices.keys.get(device) else { return };
        if !keys.pad.as_ref().is_some_and(|p| p.has_layer(layer)) {
            log::warn!("pads: {device} has no layer {layer:?}");
            return;
        }
        let note = format!("{}: {layer}", if keys.name.is_empty() { "Macro Pad" } else { &keys.name });
        self.devices.layers.insert(device.to_owned(), layer.to_owned());
        self.show_note(&note);
    }

    /// `watch_devices`, from Settings: request `id` hears which devices there are,
    /// and each button pressed.
    pub(super) fn watch_devices(
        &mut self,
        id: u64,
        from: &Sender,
        p: &WatchDevicesParams,
    ) -> Result<(), String> {
        if !self.is_window_of(from, p.window) {
            return Err(format!("no window {} of yours", p.window));
        }
        if let Some((old, _)) = self.devices.watching.replace((id, p.window)) {
            self.outbox.push(Out::Respond { id: old, result: Ok(Value::Null) });
        }
        self.tell_devices();
        Ok(())
    }

    /// Settings stopped `watch_devices` request `id`. Whether that was it.
    pub(super) fn cancel_devices(&mut self, id: u64) -> bool {
        self.devices.watching.take_if(|(w, _)| *w == id).is_some()
    }

    fn tell_devices(&mut self) {
        let Some((id, _)) = self.devices.watching else { return };
        // One device may be several to the kernel: a keyboard and its volume knob.
        let mut devices: Vec<InputDevice> = Vec::new();
        for c in &self.devices.connected {
            if !devices.iter().any(|d| d.id == c.id) {
                devices.push(InputDevice { id: c.id.clone(), name: c.name.clone() });
            }
        }
        self.outbox.push(Out::Part { id, data: json!(DeviceEvent::Devices { devices }) });
    }

    /// Tell Settings of a button pressed, if it's on top and watching. Whether it was.
    fn show_press(&mut self, device: &str, button: u32) -> bool {
        let Some((id, window)) = self.devices.watching else { return false };
        if self.top_window().and_then(|f| self.apps.window_of(f)) != Some(window) {
            return false;
        }
        let event = DeviceEvent::Pressed { device: device.to_owned(), button };
        self.outbox.push(Out::Part { id, data: json!(event) });
        true
    }
}
