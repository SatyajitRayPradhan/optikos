use eframe::egui;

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

#[derive(Default)]
struct TestApp {
    clicks: u32,
    username: String,
    password: String,
    remember_me: bool,
}

impl eframe::App for TestApp {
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