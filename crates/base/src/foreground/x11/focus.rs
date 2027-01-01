//! A window manager can publish _NET_ACTIVE_WINDOW after keyboard focus
//! has moved, or leave the old ID behind when a client closes. Recheck
//! before shortcut and playback decisions, including within one tick.
use super::{Cell, Desktop, ReplyError};
use x11rb::protocol::xproto::*;

// These names live for the connection. Never cache window properties,
// focus, visibility or parentage. A missing atom can appear later.
#[derive(Default)]
pub(super) struct Names {
    active: Cell<Atom>,
    state: Cell<Atom>,
    pid: Cell<Atom>,
    leader: Cell<Atom>,
}

fn atom(d: &Desktop, slot: &Cell<Atom>, name: &[u8]) -> Result<Atom, ReplyError> {
    if slot.get() == 0 {
        slot.set(d.conn.intern_atom(true, name)?.reply()?.atom);
    }
    Ok(slot.get())
}

fn one_window(value: &GetPropertyReply) -> Option<Window> {
    if value.type_ != u32::from(AtomEnum::WINDOW) || value.bytes_after != 0 || value.value_len != 1
    {
        return None;
    }
    value.value32()?.next().filter(|&id| id != 0)
}

pub(super) fn identity(d: &Desktop) -> Result<Option<u64>, ReplyError> {
    let active = atom(d, &d.focus.active, b"_NET_ACTIVE_WINDOW")?;
    if active == 0 {
        return Ok(None);
    }
    // Group independent requests into two round trips for a client or
    // its immediate child. These checks also run between playback steps.
    let value = d
        .conn
        .get_property(false, d.root, active, AtomEnum::WINDOW, 0, 1)?;
    let focus = d.conn.get_input_focus()?;
    let Some(window) = one_window(&value.reply()?).filter(|&id| id != d.root) else {
        return Ok(None);
    };
    let focus = focus.reply()?.focus;
    let bounds = d.conn.get_geometry(window)?;
    let attributes = d.conn.get_window_attributes(window)?;
    let matches = accepts(
        d.root,
        window,
        focus,
        |id| {
            let tree = d.conn.query_tree(id)?.reply()?;
            Ok((tree.root, tree.parent))
        },
        |id| other_client(d, window, id),
    )?;
    let live = viewable(d.root, bounds.reply()?, attributes.reply()?);
    Ok((matches && live).then_some(u64::from(window)))
}

fn viewable(root: Window, bounds: GetGeometryReply, attributes: GetWindowAttributesReply) -> bool {
    bounds.root == root && attributes.map_state == MapState::VIEWABLE
}

fn accepts(
    root: Window,
    active: Window,
    mut focus: Window,
    mut parent: impl FnMut(Window) -> Result<(Window, Window), ReplyError>,
    mut other_client: impl FnMut(Window) -> Result<bool, ReplyError>,
) -> Result<bool, ReplyError> {
    // Grabs and window-manager proxies need not expose a separate client.
    // Keep the verified active window when there is no contrary owner.
    if focus == active || focus == root || focus <= u32::from(InputFocus::POINTER_ROOT) {
        return Ok(true);
    }
    let mut ancestors = Vec::new();
    // Bound the work even if windows are repeatedly reparented while walking.
    for _ in 0..32 {
        let (screen, next) = parent(focus)?;
        if screen != root || next == 0 {
            return Ok(false);
        }
        if next == active {
            return Ok(true);
        }
        ancestors.push(focus);
        if next == root {
            for id in ancestors {
                if other_client(id)? {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        focus = next;
    }
    Ok(false)
}

fn other_client(d: &Desktop, active: Window, id: Window) -> Result<bool, ReplyError> {
    // A managed client remains a different window even when it shares
    // the same process and group leader. Do not read titles or class text.
    let state = atom(d, &d.focus.state, b"WM_STATE")?;
    let pid = atom(d, &d.focus.pid, b"_NET_WM_PID")?;
    let header = |key: Atom, ty: Atom| {
        (key != 0)
            .then(|| d.conn.get_property(false, id, key, ty, 0, 0))
            .transpose()
    };
    let managed = header(state, state)?;
    let owner = header(pid, AtomEnum::CARDINAL.into())?;
    if let Some(managed) = managed
        && managed.reply()?.bytes_after != 0
    {
        return Ok(true);
    }
    let Some(owner) = owner else {
        return Ok(false);
    };
    if owner.reply()?.bytes_after == 0 {
        return Ok(false);
    }
    // A window-manager frame or unmanaged client leader can take focus.
    // A sibling merely pointing to the same leader cannot substitute for it.
    let leader = atom(d, &d.focus.leader, b"WM_CLIENT_LEADER")?;
    let frame = d.conn.query_tree(active)?;
    let leader = if leader == 0 {
        None
    } else {
        one_window(
            &d.conn
                .get_property(false, active, leader, AtomEnum::WINDOW, 0, 1)?
                .reply()?,
        )
    };
    Ok(frame.reply()?.parent != id && leader != Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_window_id_must_have_the_right_type_and_width() {
        let mut reply = GetPropertyReply {
            format: 32,
            type_: AtomEnum::WINDOW.into(),
            value_len: 1,
            value: 123_u32.to_ne_bytes().to_vec(),
            ..Default::default()
        };
        assert_eq!(one_window(&reply), Some(123));
        reply.bytes_after = 4;
        assert_eq!(one_window(&reply), None);
        reply.bytes_after = 0;
        reply.type_ = AtomEnum::CARDINAL.into();
        assert_eq!(one_window(&reply), None);
        reply.type_ = AtomEnum::WINDOW.into();
        reply.format = 8;
        assert_eq!(one_window(&reply), None);
        reply.format = 32;
        reply.value.fill(0);
        assert_eq!(one_window(&reply), None);
    }

    #[test]
    fn a_hidden_or_foreign_window_cannot_retain_focus() {
        let bounds = GetGeometryReply {
            root: 8,
            ..Default::default()
        };
        let attr = |map_state| GetWindowAttributesReply {
            map_state,
            ..Default::default()
        };
        assert!(viewable(8, bounds, attr(MapState::VIEWABLE)));
        assert!(!viewable(9, bounds, attr(MapState::VIEWABLE)));
        assert!(!viewable(8, bounds, attr(MapState::UNMAPPED)));
        assert!(!viewable(8, bounds, attr(MapState::UNVIEWABLE)));
    }

    #[test]
    fn root_grabs_and_nested_focus_belong_to_the_advertised_client() -> Result<(), ReplyError> {
        for focus in [0, 1, 8, 10, 11, 12] {
            assert!(accepts(
                8,
                10,
                focus,
                |id| {
                    assert!(matches!(id, 11 | 12));
                    Ok((8, id - 1))
                },
                |_| unreachable!("descendant")
            )?);
        }
        Ok(())
    }

    #[test]
    fn another_client_above_the_focus_child_stops_playback() -> Result<(), ReplyError> {
        let tree = |id| Ok((8, if id == 22 { 21 } else { 8 }));
        assert!(!accepts(8, 10, 22, tree, |id| Ok(id == 21))?);
        assert!(!accepts(8, 10, 22, tree, |id| Ok(id == 22))?);
        assert!(accepts(8, 10, 22, tree, |_| Ok(false))?);
        assert!(!accepts(8, 10, 22, |_| Ok((9, 10)), |_| Ok(false))?);
        assert!(!accepts(8, 10, 22, |_| Ok((8, 0)), |_| Ok(false))?);
        assert!(!accepts(8, 10, 22, |id| Ok((8, id)), |_| Ok(false))?);
        Ok(())
    }
}
