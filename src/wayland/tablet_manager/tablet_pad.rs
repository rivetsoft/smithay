//! Tablet pads: the buttons, rings and strips on a tablet, outside its tools.
//!
//! A pad is added to a [`TabletSeat`] with [`TabletSeat::add_wp_pad`], usually on the
//! `DeviceAdded` event of a device with the [`TabletPad`](crate::backend::input::DeviceCapability::TabletPad)
//! capability, together with the [`Tablet`] it is a part of (libinput puts both in one device
//! group). Every client that binds the tablet seat is told of it. The compositor picks the
//! surface that gets the pad's events with [`TabletPadHandle::set_focus`] (usually the one with
//! the keyboard), and passes the pad's buttons, rings and strips on with the handle's methods.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

use wayland_protocols::wp::tablet::zv2::server::{
    zwp_tablet_pad_group_v2::ZwpTabletPadGroupV2,
    zwp_tablet_pad_ring_v2::{self, ZwpTabletPadRingV2},
    zwp_tablet_pad_strip_v2::{self, ZwpTabletPadStripV2},
    zwp_tablet_pad_v2::{self, ZwpTabletPadV2},
    zwp_tablet_seat_v2::ZwpTabletSeatV2,
};
use wayland_server::{
    Client, Dispatch, DisplayHandle, Resource, backend::ObjectId, protocol::wl_surface::WlSurface,
};

use crate::input::tablet::{Tablet, TabletSeat, TabletSeatHandler, WeakTablet};
use crate::utils::Serial;
use crate::wayland::Dispatch2;

/// Description of a tablet pad
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct TabletPadDescriptor {
    /// The pad's device name
    pub name: String,
    /// Path to the device
    pub syspath: Option<PathBuf>,
    /// How many buttons the pad has
    pub buttons: u32,
    /// The pad's groups. A pad has at least one: a pad described with none is given one with
    /// every button.
    pub groups: Vec<TabletPadGroupDescriptor>,
}

/// One group of a tablet pad's buttons, rings and strips, which switch modes together
#[derive(Debug, Clone, Default, Hash, Eq, PartialEq)]
pub struct TabletPadGroupDescriptor {
    /// The numbers of the pad's buttons in this group
    pub buttons: Vec<u32>,
    /// The numbers of the pad's rings in this group
    pub rings: Vec<u32>,
    /// The numbers of the pad's strips in this group
    pub strips: Vec<u32>,
    /// How many modes the group has (0 when it has none)
    pub modes: u32,
}

#[derive(Debug)]
struct GroupInstance {
    group: ZwpTabletPadGroupV2,
    rings: Vec<ZwpTabletPadRingV2>,
    strips: Vec<ZwpTabletPadStripV2>,
}

#[derive(Debug)]
struct PadInstance {
    pad: ZwpTabletPadV2,
    seat_id: ObjectId,
    groups: Vec<GroupInstance>,
    entered: Option<WlSurface>,
}

#[derive(Debug)]
struct PadInner {
    desc: TabletPadDescriptor,
    tablet: Option<WeakTablet>,
    instances: Vec<PadInstance>,
    focus: Option<WlSurface>,
    modes: Vec<u32>,
}

/// Handle to a tablet pad
#[derive(Debug, Clone)]
pub struct TabletPadHandle {
    arc: Arc<Mutex<PadInner>>,
}

impl PartialEq for TabletPadHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.arc, &other.arc)
    }
}

/// Where a ring or a strip was moved from
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadAxisSource {
    /// A finger on it, which lifting stops
    Finger,
    /// Anything else, or not known
    Unknown,
}

fn groups_of(desc: &TabletPadDescriptor) -> Vec<TabletPadGroupDescriptor> {
    if desc.groups.is_empty() {
        vec![TabletPadGroupDescriptor {
            buttons: (0..desc.buttons).collect(),
            ..Default::default()
        }]
    } else {
        desc.groups.clone()
    }
}

impl TabletPadHandle {
    fn new(desc: TabletPadDescriptor, tablet: Option<&Tablet>) -> Self {
        let modes = vec![0; groups_of(&desc).len()];
        Self {
            arc: Arc::new(Mutex::new(PadInner {
                desc,
                tablet: tablet.map(Tablet::downgrade),
                instances: Vec::new(),
                focus: None,
                modes,
            })),
        }
    }

    /// The pad's description
    pub fn descriptor(&self) -> TabletPadDescriptor {
        self.arc.lock().unwrap().desc.clone()
    }

    /// The tablet the pad is a part of, if it was given one and the tablet is still there
    pub fn tablet(&self) -> Option<Tablet> {
        self.arc
            .lock()
            .unwrap()
            .tablet
            .as_ref()
            .and_then(WeakTablet::upgrade)
    }

    /// Tell the pad which tablet it is a part of. Clients that know of the pad already hear of it
    /// on the next focus change.
    pub fn set_tablet(&self, tablet: Option<&Tablet>) {
        self.arc.lock().unwrap().tablet = tablet.map(Tablet::downgrade);
    }

    /// The surface that has the pad's events
    pub fn focus(&self) -> Option<WlSurface> {
        self.arc.lock().unwrap().focus.clone()
    }

    /// The mode each group is in
    pub fn modes(&self) -> Vec<u32> {
        self.arc.lock().unwrap().modes.clone()
    }

    pub(super) fn new_instance<D>(&self, client: &Client, dh: &DisplayHandle, seat: &ZwpTabletSeatV2)
    where
        D: Dispatch<ZwpTabletPadV2, TabletPadUserData>,
        D: Dispatch<ZwpTabletPadGroupV2, TabletPadPartUserData>,
        D: Dispatch<ZwpTabletPadRingV2, TabletPadPartUserData>,
        D: Dispatch<ZwpTabletPadStripV2, TabletPadPartUserData>,
        D: 'static,
    {
        let mut inner = self.arc.lock().unwrap();
        let version = seat.version();
        let Ok(pad) = client.create_resource::<ZwpTabletPadV2, _, D>(
            dh,
            version,
            TabletPadUserData {
                pad: Arc::downgrade(&self.arc),
            },
        ) else {
            return;
        };
        seat.pad_added(&pad);
        if let Some(path) = inner.desc.syspath.as_ref().and_then(|p| p.to_str()) {
            pad.path(path.to_owned());
        }
        if inner.desc.buttons > 0 {
            pad.buttons(inner.desc.buttons);
        }
        let mut groups = Vec::new();
        for desc in groups_of(&inner.desc) {
            let Ok(group) =
                client.create_resource::<ZwpTabletPadGroupV2, _, D>(dh, version, TabletPadPartUserData)
            else {
                continue;
            };
            pad.group(&group);
            group.buttons(desc.buttons.iter().flat_map(|b| b.to_ne_bytes()).collect());
            let rings = (0..desc.rings.len())
                .filter_map(|_| {
                    let ring = client
                        .create_resource::<ZwpTabletPadRingV2, _, D>(dh, version, TabletPadPartUserData)
                        .ok()?;
                    group.ring(&ring);
                    Some(ring)
                })
                .collect();
            let strips = (0..desc.strips.len())
                .filter_map(|_| {
                    let strip = client
                        .create_resource::<ZwpTabletPadStripV2, _, D>(dh, version, TabletPadPartUserData)
                        .ok()?;
                    group.strip(&strip);
                    Some(strip)
                })
                .collect();
            if desc.modes > 0 {
                group.modes(desc.modes);
            }
            group.done();
            groups.push(GroupInstance { group, rings, strips });
        }
        pad.done();
        inner.instances.push(PadInstance {
            pad,
            seat_id: seat.id(),
            groups,
            entered: None,
        });
    }

    /// Give the pad's events to `focus` (or to nothing). The client hears the pad enter only if it
    /// knows of the pad and of its tablet; it hears the mode each group is in right after.
    pub fn set_focus(&self, focus: Option<&WlSurface>, serial: Serial, time: u32) {
        let mut inner = self.arc.lock().unwrap();
        inner.focus = focus.cloned();
        let tablet = inner.tablet.as_ref().and_then(WeakTablet::upgrade);
        let modes = inner.modes.clone();
        for i in &mut inner.instances {
            let wanted = focus.filter(|s| s.id().same_client_as(&i.pad.id()));
            if i.entered.as_ref() == wanted {
                continue;
            }
            if let Some(old) = i.entered.take() {
                if old.is_alive() {
                    i.pad.leave(serial.into(), &old);
                }
            }
            let Some(surface) = wanted else { continue };
            let Some(wp_tablet) = tablet
                .as_ref()
                .and_then(|t| t.arc.wp_tablet.focused_tablet_for_seat(surface, &i.seat_id))
            else {
                continue;
            };
            i.pad.enter(serial.into(), &wp_tablet, surface);
            for (g, mode) in i.groups.iter().zip(&modes) {
                g.group.mode_switch(time, serial.into(), *mode);
            }
            i.entered = Some(surface.clone());
        }
    }

    fn entered(&self, mut f: impl FnMut(&PadInstance)) {
        let inner = self.arc.lock().unwrap();
        for i in inner.instances.iter().filter(|i| i.entered.is_some()) {
            f(i);
        }
    }

    /// A button pressed or let go
    pub fn button(&self, time: u32, button: u32, pressed: bool) {
        let state = if pressed {
            zwp_tablet_pad_v2::ButtonState::Pressed
        } else {
            zwp_tablet_pad_v2::ButtonState::Released
        };
        self.entered(|i| i.pad.button(time, button, state));
    }

    /// Where in the pad's groups its ring or strip `number` is
    fn place(&self, number: u32, ring: bool) -> Option<(usize, usize)> {
        let inner = self.arc.lock().unwrap();
        groups_of(&inner.desc).iter().enumerate().find_map(|(g, desc)| {
            let list = if ring { &desc.rings } else { &desc.strips };
            list.iter().position(|n| *n == number).map(|at| (g, at))
        })
    }

    /// Ring `number` turned to `angle` degrees clockwise from its top, or let go of (`None`)
    pub fn ring(&self, time: u32, number: u32, angle: Option<f64>, source: PadAxisSource) {
        let Some((g, at)) = self.place(number, true) else {
            return;
        };
        self.entered(|i| {
            let Some(ring) = i.groups.get(g).and_then(|g| g.rings.get(at)) else {
                return;
            };
            if source == PadAxisSource::Finger {
                ring.source(zwp_tablet_pad_ring_v2::Source::Finger);
            }
            match angle {
                Some(a) => ring.angle(a),
                None => ring.stop(),
            }
            ring.frame(time);
        });
    }

    /// Strip `number` touched at `position`, from 0 at its top or left to 1, or let go of (`None`)
    pub fn strip(&self, time: u32, number: u32, position: Option<f64>, source: PadAxisSource) {
        let Some((g, at)) = self.place(number, false) else {
            return;
        };
        self.entered(|i| {
            let Some(strip) = i.groups.get(g).and_then(|g| g.strips.get(at)) else {
                return;
            };
            if source == PadAxisSource::Finger {
                strip.source(zwp_tablet_pad_strip_v2::Source::Finger);
            }
            match position {
                Some(p) => strip.position((p.clamp(0.0, 1.0) * 65535.0).round() as u32),
                None => strip.stop(),
            }
            strip.frame(time);
        });
    }

    /// Group `group` switched to `mode`. Nothing is sent when it is already in it.
    pub fn mode_switch(&self, time: u32, serial: Serial, group: usize, mode: u32) {
        {
            let mut inner = self.arc.lock().unwrap();
            match inner.modes.get_mut(group) {
                Some(m) if *m != mode => *m = mode,
                _ => return,
            }
        }
        self.entered(|i| {
            if let Some(g) = i.groups.get(group) {
                g.group.mode_switch(time, serial.into(), mode);
            }
        });
    }

    fn removed(&self) {
        let mut inner = self.arc.lock().unwrap();
        for i in inner.instances.drain(..) {
            i.pad.removed();
        }
        inner.focus = None;
    }
}

impl<D: TabletSeatHandler + 'static> TabletSeat<D> {
    /// Add a tablet pad to the seat and tell every client of it. `tablet`: the tablet the pad is a
    /// part of, which clients are told the pad entered a surface with.
    ///
    /// A pad already known by the same description is removed first.
    pub fn add_wp_pad(
        &self,
        dh: &DisplayHandle,
        desc: &TabletPadDescriptor,
        tablet: Option<&Tablet>,
    ) -> TabletPadHandle
    where
        D: Dispatch<ZwpTabletPadV2, TabletPadUserData>,
        D: Dispatch<ZwpTabletPadGroupV2, TabletPadPartUserData>,
        D: Dispatch<ZwpTabletPadRingV2, TabletPadPartUserData>,
        D: Dispatch<ZwpTabletPadStripV2, TabletPadPartUserData>,
    {
        let mut inner = self.arc.lock().unwrap();
        if let Some(old) = inner.pads.remove(desc) {
            old.removed();
        }
        let pad = TabletPadHandle::new(desc.clone(), tablet);
        for seat in inner.instances.iter() {
            let Ok(seat) = seat.upgrade() else { continue };
            if let Ok(client) = dh.get_client(seat.id()) {
                pad.new_instance::<D>(&client, dh, &seat);
            }
        }
        inner.pads.insert(desc.clone(), pad.clone());
        pad
    }

    /// Get a handle to a tablet pad
    pub fn get_pad(&self, desc: &TabletPadDescriptor) -> Option<TabletPadHandle> {
        self.arc.lock().unwrap().pads.get(desc).cloned()
    }

    /// Every tablet pad on the seat
    pub fn pads(&self) -> Vec<TabletPadHandle> {
        self.arc.lock().unwrap().pads.values().cloned().collect()
    }

    /// Remove a tablet pad: clients hear it was removed.
    pub fn remove_pad(&self, desc: &TabletPadDescriptor) {
        if let Some(pad) = self.arc.lock().unwrap().pads.remove(desc) {
            pad.removed();
        }
    }
}

/// User data of a ZwpTabletPadV2 object
#[derive(Debug)]
pub struct TabletPadUserData {
    pad: Weak<Mutex<PadInner>>,
}

impl<D: 'static> Dispatch2<ZwpTabletPadV2, D> for TabletPadUserData {
    fn request(
        &self,
        _state: &mut D,
        _client: &Client,
        _resource: &ZwpTabletPadV2,
        _request: zwp_tablet_pad_v2::Request,
        _dh: &DisplayHandle,
        _data_init: &mut wayland_server::DataInit<'_, D>,
    ) {
        // set_feedback is a hint the compositor may show; destroy needs nothing here.
    }

    fn destroyed(&self, _state: &mut D, _client: wayland_server::backend::ClientId, pad: &ZwpTabletPadV2) {
        if let Some(inner) = self.pad.upgrade() {
            inner.lock().unwrap().instances.retain(|i| i.pad.id() != pad.id());
        }
    }
}

/// User data of a pad's group, ring and strip objects
#[derive(Debug)]
pub struct TabletPadPartUserData;

impl<I: Resource, D: 'static> Dispatch2<I, D> for TabletPadPartUserData {
    fn request(
        &self,
        _state: &mut D,
        _client: &Client,
        _resource: &I,
        _request: I::Request,
        _dh: &DisplayHandle,
        _data_init: &mut wayland_server::DataInit<'_, D>,
    ) {
        // Only set_feedback and destroy: nothing to do.
    }
}
