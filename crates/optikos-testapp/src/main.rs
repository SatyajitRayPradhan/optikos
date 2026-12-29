//! Minimal end-to-end GUI fixture application for testing Optikos tree capture,
//! sensitive-field redaction, text entry, toggling, and button click actions.
//!
//! Renders a small native window via `eframe` / `egui` containing a username field,
//! a masked password field, a `"Remember me"` checkbox, an `"Increment"` button,
//! and a live click counter label.

use eframe::egui;

/// Entry point that configures and launches the `"Optikos TestApp"` native window.
///
/// Sets the viewport title to `"Optikos TestApp"` and the initial inner size to
/// `420.0 x 320.0` logical pixels, then hands control to [`eframe::run_native`]
/// with a default-initialized [`TestApp`] state.
///
/// # Returns
/// - `Ok(())` when the window closes cleanly.
/// - `Err(eframe::Error)` if creating the native window or graphics context fails.
fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Optikos TestApp")
            .with_inner_size([420.0, 320.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Optikos TestApp",
        options,
        Box::new(|_cc| Ok(Box::new(TestApp::default()))),
    )
}

/// Immediate-mode UI state held across frames for the Optikos E2E test fixture.
///
/// All fields implement [`Default`] (`0`, empty strings, `false`) so the app starts
/// in a clean, deterministic state for automated tests.
#[derive(Default)]
struct TestApp {
    /// Number of times the `"Increment"` button has been clicked.
    clicks: u32,
    /// Current text entered in the single-line `"Username:"` text field.
    username: String,
    /// Current text entered in the masked `"Password:"` field (used to verify
    /// sensitive-field redaction and `PASSWORD` capability detection).
    password: String,
    /// Checked state of the `"Remember me"` checkbox (used to verify toggle actions
    /// and `CHECKED` state reporting).
    remember_me: bool,
}

/// Implements `eframe`'s application loop for [`TestApp`].
impl eframe::App for TestApp {
    /// Renders one frame of the fixture UI inside an `egui::CentralPanel`.
    ///
    /// Lays out the following accessible controls in top-to-bottom order:
    /// - Heading: `"Optikos E2E Fixture"`
    /// - `"Username:"` label paired with a single-line text edit bound to `self.username`
    /// - `"Password:"` label paired with a masked (`password(true)`) single-line text
    ///   edit bound to `self.password`
    /// - `"Remember me"` checkbox bound to `self.remember_me`
    /// - `"Increment"` button that increments `self.clicks` on click
    /// - Dynamic label displaying `"Clicks: <count>"`
    ///
    /// # Inputs
    /// - `&mut self`: Mutable [`TestApp`] state updated by user or automated input.
    /// - `ctx`: Shared [`egui::Context`] for drawing widgets and handling events.
    /// - `_frame`: Platform window frame handle (unused).
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Optikos E2E Fixture");
            ui.separator();

            ui.horizontal(|ui| {
                ui.label("Username:");
                ui.text_edit_singleline(&mut self.username);
            });

            ui.horizontal(|ui| {
                ui.label("Password:");
                ui.add(egui::TextEdit::singleline(&mut self.password).password(true));
            });

            ui.checkbox(&mut self.remember_me, "Remember me");

            ui.separator();

            if ui.button("Increment").clicked() {
                self.clicks += 1;
            }
            ui.label(format!("Clicks: {}", self.clicks));
        });
    }
}