//! The event contract consumed by the application thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use deadlib_platform::input::KeyCode;

use crate::dpi::{PhysicalPosition, PhysicalSize};
use crate::event_loop::ActiveEventLoop;
use crate::window::WindowId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlFlow {
    Poll,
    Wait,
    WaitUntil(Instant),
}

/// Window keyboard text borrows the native event for the duration of dispatch.
/// Gameplay keys use the timestamped native input path when it can read them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent<'a> {
    pub code: Option<KeyCode>,
    pub pressed: bool,
    pub repeat: bool,
    pub text: Option<&'a str>,
}

static MOUSE_EVENTS: AtomicBool = AtomicBool::new(false);

/// Ask for [`WindowEvent::Mouse`]. Off by default, so an application without
/// mouse controls never handles a pointer message. Call it before creating
/// the window. Windows, X11 and Wayland deliver them; macOS does not yet.
pub fn set_mouse_events(enabled: bool) {
    MOUSE_EVENTS.store(enabled, Ordering::Relaxed);
}

#[inline(always)]
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn mouse_events() -> bool {
    MOUSE_EVENTS.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MouseEvent {
    /// The pointer's position in the window's physical pixels.
    Moved(PhysicalPosition<i32>),
    /// The primary button changed.
    Button { pressed: bool },
    /// The wheel turned this many notches; positive is away from the user.
    Wheel(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowEvent<'a> {
    CloseRequested,
    Resized(PhysicalSize<u32>),
    Focused(bool),
    Occluded(bool),
    KeyboardInput { event: KeyEvent<'a> },
    Mouse(MouseEvent),
    RedrawRequested,
}

pub trait ApplicationHandler<T: 'static = ()> {
    fn new_events(&mut self, _event_loop: &ActiveEventLoop) {}
    fn resumed(&mut self, event_loop: &ActiveEventLoop);
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: T) {}
    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent<'_>,
    );
    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {}
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {}
}
