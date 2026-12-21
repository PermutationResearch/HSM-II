#[test]
fn auto_dispatch_sft_capture_never_persists_a_pending_result() {
    // The SFT capture teardown lives in http_ops.rs (the scheduler loop moved
    // there); this scan follows the code, not the file it started in.
    let source = include_str!("../http_ops.rs");
    let start = source
        .find("// ── SFT capture teardown")
        .expect("auto-dispatch SFT teardown");
    let end = source[start..]
        .find("let succeeded =")
        .map(|offset| start + offset)
        .expect("end of auto-dispatch SFT teardown");
    let sft = &source[start..end];
    assert!(sft.contains("projected_run_status != \"settlement_pending\""));
    assert!(sft.contains("crate::sft::write_trace"));
}
