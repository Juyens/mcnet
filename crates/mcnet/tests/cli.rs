//! Snapshot tests of the command line, human and JSON output.
//! Run with `TRYCMD=overwrite` to update the snapshots after a change.

#[test]
fn cli() {
    trycmd::TestCases::new()
        .register_bin("mcnet", trycmd::cargo::cargo_bin!("mcnet"))
        .case("tests/cmd/*.trycmd");
}
