use std::sync::Mutex;

use crate::{utils::Rectangle, utils::Serial, wayland::Dispatch2};

use wayland_protocols::xdg::shell::server::{xdg_positioner, xdg_positioner::XdgPositioner};

use wayland_server::{DataInit, DisplayHandle, Resource, WEnum};

use super::{PositionerState, XdgShellHandler};

/*
 * xdg_positioner
 */

/// The furthest a positioner's offset or anchor rectangle may reach, and the largest size it may
/// ask for. A client may send any 32-bit value; kept within this, the sums a popup's geometry
/// is made from can't overflow.
const POSITIONER_LIMIT: i32 = 1 << 20;

fn within_limit(value: i32) -> i32 {
    value.clamp(-POSITIONER_LIMIT, POSITIONER_LIMIT)
}

/// User data for Xdg Positioner
#[derive(Default, Debug)]
pub struct XdgPositionerUserData {
    pub(crate) inner: Mutex<PositionerState>,
}

impl<D> Dispatch2<XdgPositioner, D> for XdgPositionerUserData
where
    D: XdgShellHandler,
    D: 'static,
{
    fn request(
        &self,
        _state: &mut D,
        _client: &wayland_server::Client,
        positioner: &XdgPositioner,
        request: xdg_positioner::Request,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        let mut state = self.inner.lock().unwrap();
        match request {
            xdg_positioner::Request::SetSize { width, height } => {
                if width < 1 || height < 1 {
                    positioner.post_error(
                        xdg_positioner::Error::InvalidInput,
                        "Invalid size for positioner.",
                    );
                } else {
                    state.rect_size = (within_limit(width), within_limit(height)).into();
                }
            }
            xdg_positioner::Request::SetAnchorRect { x, y, width, height } => {
                if width < 1 || height < 1 {
                    positioner.post_error(
                        xdg_positioner::Error::InvalidInput,
                        "Invalid size for positioner's anchor rectangle.",
                    );
                } else {
                    state.anchor_rect = Rectangle::new(
                        (within_limit(x), within_limit(y)).into(),
                        (within_limit(width), within_limit(height)).into(),
                    );
                }
            }
            xdg_positioner::Request::SetAnchor { anchor } => {
                if let WEnum::Value(anchor) = anchor {
                    state.anchor_edges = anchor;
                }
            }
            xdg_positioner::Request::SetGravity { gravity } => {
                if let WEnum::Value(gravity) = gravity {
                    state.gravity = gravity;
                }
            }
            xdg_positioner::Request::SetConstraintAdjustment {
                constraint_adjustment,
            } => {
                if let WEnum::Value(constraint_adjustment) = constraint_adjustment {
                    state.constraint_adjustment = constraint_adjustment;
                }
            }
            xdg_positioner::Request::SetOffset { x, y } => {
                state.offset = (within_limit(x), within_limit(y)).into();
            }
            xdg_positioner::Request::SetReactive => {
                state.reactive = true;
            }
            xdg_positioner::Request::SetParentSize {
                parent_width,
                parent_height,
            } => {
                if parent_width < 0 || parent_height < 0 {
                    positioner.post_error(
                        xdg_positioner::Error::InvalidInput,
                        "Invalid size for positioner's parent size.",
                    );
                } else {
                    state.parent_size = (parent_width > 0 && parent_height > 0)
                        .then(|| (within_limit(parent_width), within_limit(parent_height)).into());
                }
            }
            xdg_positioner::Request::SetParentConfigure { serial } => {
                state.parent_configure = Some(Serial::from(serial));
            }
            xdg_positioner::Request::Destroy => {
                // handled by destructor
            }
            _ => unreachable!(),
        }
    }
}
