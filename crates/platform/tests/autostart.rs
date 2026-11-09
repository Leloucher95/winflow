#[cfg(windows)]
#[test]
fn autostart_roundtrip() {
    use winflow_platform::autostart::*;
    let name = "Winflow Agent Test";
    let exe = std::env::temp_dir().join("winflow-agent.exe");
    set_autostart_named(name, true, &exe).unwrap();
    assert!(is_autostart_enabled_named(name).unwrap());
    set_autostart_named(name, false, &exe).unwrap();
    assert!(!is_autostart_enabled_named(name).unwrap());
    // Removing an absent value is not an error.
    set_autostart_named(name, false, &exe).unwrap();
}
