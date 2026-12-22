use super::{inspect_window_on, with_custom_title_bar};
use crate::WindowsPlatform;
use crate::window::WindowsWindowInner;
use futures::{FutureExt, StreamExt, channel::mpsc};
use gpui::{
    App, AsyncWindowContext, Bounds, DispatchEventResult, FocusHandle, InputHandler, MouseButton,
    Pixels, PlatformInput, Point, ScrollDelta, ScrollSource, UTF16Selection, Window, WindowBounds,
    canvas, div, point, prelude::*, px,
};
use std::{cell::RefCell, ops::Range, rc::Rc};
use windows::Win32::{
    Foundation::{LPARAM, POINT, WPARAM},
    Graphics::Gdi::ClientToScreen,
    UI::{
        Input::KeyboardAndMouse::{GetCapture, VK_F8},
        WindowsAndMessaging::*,
    },
};

#[test]
fn function_key_messages_reach_the_window_in_order() -> anyhow::Result<()> {
    let platform = Rc::new(WindowsPlatform::for_window_tests()?);
    let (down, up) = inspect_window_on(
        platform.clone(),
        WindowBounds::Windowed,
        None,
        async move |cx, hwnd, _| {
            let (send, mut received) = mpsc::unbounded();
            let inner = platform.window_for_test(hwnd).unwrap();
            let callback = &inner.state.callbacks.windows_keyboard;
            let mut dispatch = callback.take().expect("native keyboard handler");
            callback.set(Some(Box::new(move |event, input| {
                if let Some(input @ (PlatformInput::KeyDown(_) | PlatformInput::KeyUp(_))) = &input
                {
                    send.unbounded_send((event, input.clone()))
                        .expect("test receiver");
                }
                dispatch(event, input)
            })));
            // Key down goes through the message loop's accelerator translation.
            let key = WPARAM(VK_F8.0.into());
            let down = 1 | (0x42 << 16);
            // SAFETY: Both messages target a live test HWND and carry only values.
            unsafe {
                PostMessageW(Some(hwnd), WM_KEYDOWN, key, LPARAM(down)).unwrap();
                PostMessageW(Some(hwnd), WM_KEYUP, key, LPARAM(down | (3 << 30))).unwrap();
            }
            let timeout = cx
                .background_executor()
                .timer(std::time::Duration::from_secs(10));
            futures::select! {
                events = async { (received.next().await, received.next().await) }.fuse() => events,
                _ = timeout.fuse() => (None, None),
            }
        },
    )?;
    assert!(
        matches!(down, Some((native, PlatformInput::KeyDown(event))) if native.kind == gpui::WindowsKeyKind::Down && native.scan_code == 0x42 && native.virtual_key == VK_F8.0 && event.keystroke.key == "f8" && !event.is_held)
    );
    assert!(
        matches!(up, Some((native, PlatformInput::KeyUp(event))) if native.kind == gpui::WindowsKeyKind::Up && native.scan_code == 0x42 && native.virtual_key == VK_F8.0 && event.keystroke.key == "f8")
    );
    Ok(())
}

#[test]
fn client_drag_captures_until_release_and_wheels_use_screen_coordinates() -> anyhow::Result<()> {
    let (captured, released, events, scale) =
        with_custom_title_bar(|window, hwnd, _, platform| {
            let inner = platform.window_for_test(hwnd).unwrap();
            let events = Rc::new(RefCell::new(Vec::new()));
            inner.state.callbacks.input.set(Some(Box::new({
                let events = events.clone();
                move |event| {
                    events.borrow_mut().push(event);
                    DispatchEventResult {
                        propagate: false,
                        default_prevented: false,
                    }
                }
            })));
            let coords = |x: i32, y: i32| LPARAM(((x & 0xffff) | (y << 16)) as isize);
            let mut screen = POINT { x: 64, y: 80 };
            // SAFETY: The HWND belongs to this UI thread. The messages contain only
            // packed integer coordinates, button flags and signed wheel deltas.
            unsafe {
                SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(coords(64, 80)));
                SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(1)), Some(coords(160, 120)));
                let captured = GetCapture() == hwnd;
                SendMessageW(hwnd, WM_LBUTTONUP, None, Some(coords(160, 120)));
                let released = GetCapture().is_invalid();
                ClientToScreen(hwnd, &mut screen).ok().unwrap();
                for message in [WM_MOUSEWHEEL, WM_MOUSEHWHEEL] {
                    for delta in [120i16, -120] {
                        SendMessageW(
                            hwnd,
                            message,
                            Some(WPARAM((delta as u16 as usize) << 16)),
                            Some(coords(screen.x, screen.y)),
                        );
                    }
                }
                (captured, released, events, window.scale_factor())
            }
        })?;
    assert!(captured && released);
    let mut events = events.take().into_iter();
    let start = point(px(64. / scale), px(80. / scale));
    let end = point(px(160. / scale), px(120. / scale));
    assert!(
        matches!(events.next(), Some(PlatformInput::MouseDown(e)) if e.button == MouseButton::Left && e.position == start)
    );
    assert!(
        matches!(events.next(), Some(PlatformInput::MouseMove(e)) if e.pressed_button == Some(MouseButton::Left) && e.position == end)
    );
    assert!(
        matches!(events.next(), Some(PlatformInput::MouseUp(e)) if e.button == MouseButton::Left && e.position == end)
    );
    for (horizontal, sign) in [(false, 1.), (false, -1.), (true, -1.), (true, 1.)] {
        let Some(PlatformInput::Scroll(event)) = events.next() else {
            panic!("missing wheel event")
        };
        assert_eq!(event.position, start);
        assert_eq!(event.source, ScrollSource::Pointer);
        let ScrollDelta::Lines(delta) = event.delta else {
            panic!("expected discrete wheel")
        };
        let (axis, other) = if horizontal || event.modifiers.shift {
            (delta.x, delta.y)
        } else {
            (delta.y, delta.x)
        };
        assert_eq!(other, 0.);
        assert_eq!(axis.signum(), sign);
    }
    Ok(())
}

#[test]
fn ime_character_commits_to_the_window_input_handler() -> anyhow::Result<()> {
    with_ime_window(async |cx, window| {
        let (_field, mut replacements) = ImeField::install(cx)?;
        // SAFETY: DefWindowProcW turns this UTF-16 unit into WM_CHAR on the live Unicode HWND.
        unsafe {
            SendMessageW(
                window.hwnd,
                WM_IME_CHAR,
                Some(WPARAM('é' as usize)),
                Some(LPARAM(1)),
            );
        }
        // DefWindowProcW can post WM_CHAR rather than dispatching it inline.
        let timeout = cx
            .background_executor()
            .timer(std::time::Duration::from_secs(10));
        let replacement = futures::select! {
            replacement = replacements.next().fuse() => replacement,
            _ = timeout.fuse() => None,
        };
        anyhow::ensure!(replacement == Some((None, "é".into())));
        Ok(())
    })
}

#[test]
fn ime_commit_invalidates_queued_cleanup() -> anyhow::Result<()> {
    with_ime_window(async |cx, window| {
        let (field, mut replacements) = ImeField::install(cx)?;
        // The queued cleanup belongs to the previous composition in the first
        // iteration, and to the current composition in the second.
        start_preedit(window, "dsa");
        end_preedit(window);
        for end_before_commit in [false, true] {
            start_preedit(window, "ni");
            if end_before_commit {
                end_preedit(window);
            }
            // SAFETY: The live test HWND receives a UTF-16 unit.
            unsafe {
                SendMessageW(
                    window.hwnd,
                    WM_CHAR,
                    Some(WPARAM('你' as usize)),
                    Some(LPARAM(1)),
                );
            }
            anyhow::ensure!(field.marked.borrow().is_empty());
            // A completed composition no longer owns subsequent marks in this field.
            field.marked.replace("hao".into());
            if !end_before_commit {
                end_preedit(window);
            }
            // SAFETY: This layout notification carries no pointers on the live test HWND.
            unsafe { SendMessageW(window.hwnd, WM_INPUTLANGCHANGE, None, None) };
            cx.foreground_executor().spawn(async {}).await;
            anyhow::ensure!(replacements.try_recv()? == (None, "你".into()));
            anyhow::ensure!(*field.marked.borrow() == "hao");
            anyhow::ensure!(replacements.try_recv().is_err());
        }
        Ok(())
    })
}

#[test]
fn ime_end_without_a_result_clears_the_preedit() -> anyhow::Result<()> {
    check_ime_cancellation(WM_IME_ENDCOMPOSITION)
}

#[test]
fn ime_language_switch_clears_the_preedit_without_an_end_message() -> anyhow::Result<()> {
    check_ime_cancellation(WM_INPUTLANGCHANGE)
}

fn check_ime_cancellation(message: u32) -> anyhow::Result<()> {
    with_ime_window(async move |cx, window| {
        let (field, mut replacements) = ImeField::install(cx)?;
        start_preedit(window, "dsa");
        anyhow::ensure!(*field.marked.borrow() == "dsa");

        // Windows can send the notification while GPUI is updating the window.
        cx.update(|_, _| {
            // SAFETY: The test owns this live HWND. Neither message passes pointers.
            unsafe { SendMessageW(window.hwnd, message, None, None) };
        })?;
        cx.foreground_executor().spawn(async {}).await;
        anyhow::ensure!(replacements.try_recv()? == (Some(0..3), String::new()));
        anyhow::ensure!(field.marked.borrow().is_empty());
        anyhow::ensure!(!window.state.ime_composing.get());
        anyhow::ensure!(replacements.try_recv().is_err());
        Ok(())
    })
}

#[test]
fn ime_restart_survives_window_deactivation_until_its_own_end() -> anyhow::Result<()> {
    with_ime_window(async |cx, window| {
        let (field, mut replacements) = ImeField::install(cx)?;
        start_preedit(window, "dsa");
        end_preedit(window);
        start_preedit(window, "ni");
        // SAFETY: A zero low word denotes WA_INACTIVE on this live test HWND.
        unsafe { SendMessageW(window.hwnd, WM_ACTIVATE, None, None) };
        cx.foreground_executor().spawn(async {}).await;
        anyhow::ensure!(*field.marked.borrow() == "ni");
        anyhow::ensure!(replacements.try_recv().is_err());

        // SAFETY: The activation message passes no pointers and targets the live test HWND.
        unsafe {
            SendMessageW(
                window.hwnd,
                WM_ACTIVATE,
                Some(WPARAM(WA_ACTIVE as usize)),
                None,
            )
        };
        cx.foreground_executor().spawn(async {}).await;
        anyhow::ensure!(*field.marked.borrow() == "ni");
        end_preedit(window);
        cx.foreground_executor().spawn(async {}).await;
        anyhow::ensure!(replacements.try_recv()? == (Some(0..2), String::new()));
        anyhow::ensure!(field.marked.borrow().is_empty());
        Ok(())
    })
}

#[test]
fn ime_start_without_preedit_leaves_existing_marked_text_untouched() -> anyhow::Result<()> {
    with_ime_window(async |cx, window| {
        let (field, mut replacements) = ImeField::install(cx)?;
        field.marked.replace("hao".into());
        // SAFETY: Both messages target the live test HWND and carry no pointers.
        unsafe {
            SendMessageW(window.hwnd, WM_IME_STARTCOMPOSITION, None, None);
            SendMessageW(window.hwnd, WM_IME_ENDCOMPOSITION, None, None);
        }
        cx.foreground_executor().spawn(async {}).await;
        anyhow::ensure!(*field.marked.borrow() == "hao");
        anyhow::ensure!(replacements.try_recv().is_err());
        Ok(())
    })
}

#[test]
fn ime_cancellation_follows_preedit_updates_to_another_field() -> anyhow::Result<()> {
    with_ime_window(async |cx, window| {
        let (_first, mut first_replacements) = ImeField::install(cx)?;
        start_preedit(window, "dsa");
        let (second, mut replacements) = ImeField::install(cx)?;
        // The same HWND can receive another GCS_COMPSTR without a second START.
        window
            .update_ime_preedit("dsan", None)
            .expect("focused input");
        anyhow::ensure!(*second.marked.borrow() == "dsan");
        // SAFETY: The test owns the live HWND. Neither message passes pointers.
        unsafe {
            SendMessageW(window.hwnd, WM_IME_ENDCOMPOSITION, None, None);
            SendMessageW(window.hwnd, WM_INPUTLANGCHANGE, None, None);
        }
        cx.foreground_executor().spawn(async {}).await;
        anyhow::ensure!(second.marked.borrow().is_empty());
        anyhow::ensure!(replacements.try_recv()? == (Some(0..4), String::new()));
        anyhow::ensure!(replacements.try_recv().is_err());
        anyhow::ensure!(first_replacements.try_recv().is_err());
        Ok(())
    })
}

#[test]
fn ime_end_preserves_a_new_composition_and_other_fields() -> anyhow::Result<()> {
    with_ime_window(async |cx, window| {
        let (field, _replacements) = ImeField::install(cx)?;
        start_preedit(window, "dsa");
        end_preedit(window);
        start_preedit(window, "ni");
        cx.foreground_executor().spawn(async {}).await;
        anyhow::ensure!(*field.marked.borrow() == "ni");

        // SAFETY: The test owns this live HWND. No pointers are passed.
        unsafe { SendMessageW(window.hwnd, WM_INPUTLANGCHANGE, None, None) };
        let (other, _replacements) = ImeField::install(cx)?;
        other.marked.replace("hao".into());
        cx.foreground_executor().spawn(async {}).await;
        anyhow::ensure!(*other.marked.borrow() == "hao");
        Ok(())
    })
}

fn with_ime_window(
    test: impl AsyncFnOnce(&mut AsyncWindowContext, &WindowsWindowInner) -> anyhow::Result<()> + 'static,
) -> anyhow::Result<()> {
    let platform = Rc::new(WindowsPlatform::for_window_tests()?);
    inspect_window_on(
        platform.clone(),
        WindowBounds::Windowed,
        None,
        async move |cx, hwnd, _| {
            let window = platform.window_for_test(hwnd).expect("test window");
            test(cx, &window).await
        },
    )?
}

fn start_preedit(inner: &WindowsWindowInner, text: &str) {
    // SAFETY: The test owns this live HWND. No pointers are passed.
    unsafe { SendMessageW(inner.hwnd, WM_IME_STARTCOMPOSITION, None, None) };
    // Supply the preedit without requiring a particular IME on the test machine.
    inner.update_ime_preedit(text, None).expect("focused input");
}

fn end_preedit(inner: &WindowsWindowInner) {
    // SAFETY: The test owns this live HWND. No pointers are passed.
    unsafe { SendMessageW(inner.hwnd, WM_IME_ENDCOMPOSITION, None, None) };
}

type TextReplacement = (Option<Range<usize>>, String);

#[derive(Clone)]
struct ImeField {
    focus: FocusHandle,
    replacements: mpsc::UnboundedSender<TextReplacement>,
    marked: Rc<RefCell<String>>,
}

impl ImeField {
    fn install(
        cx: &mut AsyncWindowContext,
    ) -> anyhow::Result<(Self, mpsc::UnboundedReceiver<TextReplacement>)> {
        let (replacements, received) = mpsc::unbounded();
        cx.update(|window, cx| {
            let field = Self {
                focus: cx.focus_handle(),
                replacements,
                marked: Rc::default(),
            };
            field.focus.focus(window, cx);
            window.replace_root(cx, |_, _| field.clone());
            window.draw(cx).clear(cx);
            (field, received)
        })
    }
}

impl Render for ImeField {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let field = self.clone();
        div().size_full().track_focus(&self.focus).child(
            canvas(
                |_, _, _| (),
                move |_, _, window, cx| window.handle_input(&field.focus, field.clone(), cx),
            )
            .size_full(),
        )
    }
}

impl InputHandler for ImeField {
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        _: &mut App,
    ) {
        self.marked.borrow_mut().clear();
        self.replacements
            .unbounded_send((range, text.into()))
            .expect("test receiver");
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut App,
    ) -> Option<UTF16Selection> {
        None
    }
    fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<Range<usize>> {
        let marked = self.marked.borrow();
        (!marked.is_empty()).then(|| 0..marked.encode_utf16().count())
    }
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        None
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) {
        self.marked.replace(text.into());
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut App) {
        self.marked.borrow_mut().clear();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<Bounds<Pixels>> {
        None
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<usize> {
        None
    }
}
