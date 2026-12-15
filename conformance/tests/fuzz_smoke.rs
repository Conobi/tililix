//! bolero runs inside this workspace (and only here), with the engine as the subject.

#[test]
fn bolero_drives_the_engine_sync_primitives() {
    bolero::check!().with_type::<u8>().for_each(|byte| {
        let m = tililix_engine::sync::Mutex::new(*byte);
        assert_eq!(*tililix_engine::sync::lock(&m), *byte);
    });
}
