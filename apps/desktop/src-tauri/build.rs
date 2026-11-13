fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "list_profiles",
            "create_profile",
            "rename_profile",
            "duplicate_profile",
            "load_profile_references",
            "save_profile_references",
            "estimate_profile_tokens",
            "list_library",
            "preview_library_item",
            "import_claude_library",
            "import_claude_mcp",
            "preview_profile_activation",
            "apply_profile_activation",
            "undo_profile_activation",
            "recover_profile_activation",
            "release_mcp_ownership",
            "run_doctor",
            "detect_setup",
        ]),
    ))
    .expect("failed to build Tauri permissions");
}
