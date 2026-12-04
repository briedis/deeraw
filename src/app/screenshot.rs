//! The Screenshot button: Deeraw gets out of the way, the OS lets you drag over a screen area, and
//! the capture is placed like an opened image. The selection runs on another thread, which sends
//! the capture (or `None` if cancelled) to `finish_screenshot`.
//!
//! macOS: `screencapture -i`. The window is ordered out and back in through AppKit, not eframe:
//! eframe runs no frames for a hidden window, so it could never show itself again. Hiding only the
//! window (not the app) keeps Deeraw the active app, so it comes back in front; macOS no longer
//! lets an app that lost activation take it back.
//!
//! Windows: the window is minimized and Snipping Tool's area selection (`ms-screenclip:`, as with
//! Win+Shift+S) is opened; it has no result but the clipboard, so the thread waits for a new image
//! there. The selection takes the foreground while open, so once another process has it again
//! without a new image, it was cancelled. The window is restored from the thread through Win32,
//! as eframe may run no frames while minimized.

use std::sync::Arc;
use std::sync::mpsc;

use super::DeerawApp;

#[cfg(target_os = "macos")]
pub(super) use platform::{follow_active_space, listen_for_launcher};

impl DeerawApp {
    /// Once the selection is done (or cancelled), hands the capture to `canvas`.
    pub(super) fn finish_screenshot(&mut self) {
        let Some(receiver) = &self.screenshot else { return };
        let image = match receiver.try_recv() {
            Ok(image) => image,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        self.screenshot = None;
        // A launcher screenshot replaces the drawing (undoably); a cancelled one keeps it.
        if std::mem::take(&mut self.screenshot_new_drawing) && image.is_some() {
            self.new_drawing();
        }
        self.opened = image.map(Arc::new);
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::process::Command;
    use std::ptr::NonNull;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    use block2::RcBlock;
    use dispatch2::DispatchQueue;
    use eframe::egui::{self, ColorImage};
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSWindowCollectionBehavior};
    use objc2_foundation::{NSDistributedNotificationCenter, NSNotification, NSOperationQueue, NSString};

    use super::super::DeerawApp;

    /// Posted by the menu bar launcher (`macos-launcher/main.swift`) to a running Deeraw, which
    /// gets no arguments from macOS.
    const SCREENSHOT_NOTIFICATION: &str = "com.briedis.deeraw.screenshot";
    /// The answer to `SCREENSHOT_NOTIFICATION`, once the window follows the active Space: only then
    /// does the launcher activate Deeraw, so that doesn't switch to the Space the window is on.
    const READY_NOTIFICATION: &str = "com.briedis.deeraw.screenshot-ready";

    /// Whether activating the window brings it to the active Space (desktop) instead of switching
    /// to its own. On while a launcher screenshot starts from another Space, so the capture is of
    /// the Space it was asked on and the window comes back there; off otherwise, as usual on macOS.
    pub(in crate::app) fn follow_active_space(on: bool) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        for window in NSApplication::sharedApplication(mtm).windows() {
            let mut behavior = window.collectionBehavior();
            behavior.set(NSWindowCollectionBehavior::MoveToActiveSpace, on);
            window.setCollectionBehavior(behavior);
        }
    }

    /// Starts listening for the launcher's screenshot requests; the flag is set on each one.
    pub(in crate::app) fn listen_for_launcher(ctx: &egui::Context) -> Arc<AtomicBool> {
        let requested = Arc::new(AtomicBool::new(false));
        let flag = requested.clone();
        let ctx = ctx.clone();
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            follow_active_space(true);
            let ready = NSString::from_str(READY_NOTIFICATION);
            // Immediately: the launcher is never the active app, which would hold it back.
            unsafe {
                NSDistributedNotificationCenter::defaultCenter()
                    .postNotificationName_object_userInfo_deliverImmediately(&ready, None, None, true)
            };
            flag.store(true, Ordering::Relaxed);
            ctx.request_repaint();
        });
        let center = NSDistributedNotificationCenter::defaultCenter();
        let name = NSString::from_str(SCREENSHOT_NOTIFICATION);
        // Delivered on the main queue, which the event loop runs. The center keeps the observer.
        let _observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(&name), None, Some(&NSOperationQueue::mainQueue()), &block)
        };
        requested
    }

    impl DeerawApp {
        /// Hides the window and starts the system's area selection on another thread. False if
        /// there's no key window yet (just after starting).
        pub(in crate::app) fn start_screenshot(&mut self, ctx: &egui::Context) -> bool {
            if self.screenshot.is_some() {
                return true;
            }
            // `ui` runs on the main thread.
            let Some(mtm) = MainThreadMarker::new() else { return false };
            let Some(window) = NSApplication::sharedApplication(mtm).keyWindow() else { return false };
            let number = window.windowNumber();
            window.orderOut(None);
            let (sender, receiver) = mpsc::channel();
            self.screenshot = Some(receiver);
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let image = capture_area();
                DispatchQueue::main().exec_async(move || {
                    let mtm = MainThreadMarker::new().expect("main queue");
                    if let Some(window) = NSApplication::sharedApplication(mtm).windowWithWindowNumber(number) {
                        window.makeKeyAndOrderFront(None);
                    }
                    follow_active_space(false);
                });
                let _ = sender.send(image);
                ctx.request_repaint();
            });
            true
        }
    }

    /// Runs `screencapture -i` (drag to select, Space for a window, Escape cancels) into a temporary
    /// file; `None` when cancelled or it failed.
    fn capture_area() -> Option<ColorImage> {
        let path = std::env::temp_dir().join(format!("deeraw-screenshot-{}.png", std::process::id()));
        let _ = std::fs::remove_file(&path);
        // -x: no camera sound.
        let status = Command::new("/usr/sbin/screencapture").args(["-i", "-x"]).arg(&path).status().ok()?;
        let image = status.success().then(|| image::open(&path).ok()).flatten();
        let _ = std::fs::remove_file(&path);
        let rgba = image?.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
    }
}

#[cfg(windows)]
mod platform {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use eframe::egui::{self, ColorImage};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetAsyncKeyState, VK_ESCAPE};
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SW_MINIMIZE, SW_RESTORE, SW_SHOWNORMAL,
        SetForegroundWindow, ShowWindow,
    };

    use super::super::DeerawApp;

    /// Time for the minimize animation, so the selection doesn't freeze the screen with Deeraw on it.
    const MINIMIZE_WAIT: Duration = Duration::from_millis(300);
    /// How often the thread checks the clipboard and the foreground window.
    const POLL: Duration = Duration::from_millis(50);
    /// Given up if the selection hasn't taken the foreground by then (Snipping Tool missing).
    const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
    /// After the selection closes, how long its image may take to reach the clipboard.
    const CLIPBOARD_WAIT: Duration = Duration::from_secs(1);

    impl DeerawApp {
        /// Minimizes the window and starts Snipping Tool's area selection, waited for on another
        /// thread. False if the window isn't active yet (just after starting).
        pub(in crate::app) fn start_screenshot(&mut self, ctx: &egui::Context) -> bool {
            if self.screenshot.is_some() {
                return true;
            }
            // `ui` runs on the window's thread, so this is Deeraw's window while it's active.
            let window = unsafe { GetActiveWindow() };
            if window.is_null() {
                return false;
            }
            unsafe { ShowWindow(window, SW_MINIMIZE) };
            let (sender, receiver) = mpsc::channel();
            self.screenshot = Some(receiver);
            let ctx = ctx.clone();
            // HWND is a pointer, which isn't Send; it's only a handle.
            let window = window as usize;
            std::thread::spawn(move || {
                let window = window as HWND;
                let image = capture_area(window);
                bring_back(window);
                let _ = sender.send(image);
                ctx.request_repaint();
            });
            true
        }
    }

    /// Restores the window (unless that was done by hand) and brings it to the front. Windows lets
    /// only the foreground app take the foreground, which is the window the selection gave it back
    /// to, so this thread shares that one's input state meanwhile.
    fn bring_back(window: HWND) {
        unsafe {
            let foreground = GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut());
            let this = GetCurrentThreadId();
            let attached = foreground != 0 && foreground != this && AttachThreadInput(this, foreground, 1) != 0;
            if IsIconic(window) != 0 {
                ShowWindow(window, SW_RESTORE);
            }
            SetForegroundWindow(window);
            if attached {
                AttachThreadInput(this, foreground, 0);
            }
        }
    }

    /// The id of the process that owns a window.
    fn process_of(window: HWND) -> u32 {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(window, &mut process) };
        process
    }

    /// Opens the area selection and waits for its image on the clipboard; `None` when it was
    /// cancelled, Snipping Tool didn't open, or Deeraw was brought back by hand.
    fn capture_area(window: HWND) -> Option<ColorImage> {
        std::thread::sleep(MINIMIZE_WAIT);
        let mut clipboard = arboard::Clipboard::new().ok()?;
        let sequence = unsafe { GetClipboardSequenceNumber() };
        let before = unsafe { GetForegroundWindow() };
        let uri: Vec<u16> = "ms-screenclip:\0".encode_utf16().collect();
        let open: Vec<u16> = "open\0".encode_utf16().collect();
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                open.as_ptr(),
                uri.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        let started = Instant::now();
        // The selection's process: it has an overlay window per display, and the one you drag on
        // takes the foreground, so the window changes while the selection is still open.
        let mut selection = None;
        let mut closed: Option<Instant> = None;
        // Escape cancels, so then there's no image to wait for. (The low bit, "pressed since the
        // last call", catches a press between polls; this first call clears it.)
        let escape = || unsafe { GetAsyncKeyState(VK_ESCAPE.into()) } != 0;
        escape();
        let mut escaped = false;
        loop {
            std::thread::sleep(POLL);
            // Several formats may be written one by one, so this retries until an image reads.
            if unsafe { GetClipboardSequenceNumber() } != sequence {
                if let Ok(image) = clipboard.get_image() {
                    let size = [image.width, image.height];
                    return Some(ColorImage::from_rgba_unmultiplied(size, &image.bytes));
                }
            }
            if unsafe { IsIconic(window) } == 0 {
                return None;
            }
            let foreground = unsafe { GetForegroundWindow() };
            match selection {
                None if foreground != before && !foreground.is_null() => selection = Some(process_of(foreground)),
                None if started.elapsed() > OPEN_TIMEOUT => return None,
                None => {}
                Some(selection) if foreground.is_null() || process_of(foreground) != selection => {
                    escaped |= escape();
                    if escaped || closed.get_or_insert_with(Instant::now).elapsed() > CLIPBOARD_WAIT {
                        return None;
                    }
                }
                Some(_) => {
                    closed = None;
                    escaped |= escape();
                }
            }
        }
    }
}
