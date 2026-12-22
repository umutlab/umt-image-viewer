#![windows_subsystem = "windows"]

fn main() {
    umt_image_viewer::app::harden();
    umt_image_viewer::app::run(std::env::args_os().nth(1).map(Into::into));
}
