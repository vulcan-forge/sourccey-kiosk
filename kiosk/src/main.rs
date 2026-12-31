// Keep the tag in the final executable so version bumps only relink the UI.
fn main() -> Result<(), String> {
    sourccey_ui::run(env!("CARGO_PKG_VERSION"))
}
