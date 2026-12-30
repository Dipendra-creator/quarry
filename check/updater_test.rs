
    /// The updater of this version, on real bundles: QUARRY_OLD_APP is replaced by QUARRY_NEW_ZIP.
    #[cfg(target_os = "macos")]
    #[::core::prelude::v1::test]
    fn check_real_bundles() {
        let Some(app) = std::env::var_os("QUARRY_OLD_APP").map(PathBuf::from) else { return };
        let zip = PathBuf::from(std::env::var_os("QUARRY_NEW_ZIP").unwrap());
        let done = install_package(&Install::MacApp(app.clone()), &zip, &std::env::temp_dir()).unwrap();
        assert!(matches!(done, Finish::Restart(_)));
        assert!(app.join("Contents/MacOS/quarry").is_file());
    }
