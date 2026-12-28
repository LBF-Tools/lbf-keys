fn main() {
    lbf_build::Resources {
        product: "LBF Keys",
        description: "LBF Keys — show keystrokes on screen for presentations and recordings",
        icon: Some("res/app.ico"),
        manifest: true,
    }
    .compile();
}
