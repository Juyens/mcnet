//! `mcnet init`: creates the folders and files of a new network.

use std::path::PathBuf;

use crate::Error;
use crate::network::{MANIFESTS, SCHEMA, SERVERS};
use crate::plan::Plan;
use crate::report::Report;
use crate::schema;

/// The root `.gitignore`: secrets and jars never go to Git.
pub const ROOT_GITIGNORE: &str = ".env\n*.jar\n";

/// Without it, Git changes line endings between Windows and Linux, and
/// hashes and secrets in text files stop matching.
pub const GITATTRIBUTES: &str = "* -text\n";

/// The starting `.env.example`.
pub const ENV_EXAMPLE: &str = "\
# Optional jar bucket, for jars without a public url
MCNET_BUCKET_ENDPOINT=
MCNET_BUCKET_NAME=
MCNET_BUCKET_ACCESS_KEY_ID=
MCNET_BUCKET_SECRET_ACCESS_KEY=
MCNET_BUCKET_REGION=
# Only when several networks share the bucket: a folder for this one
MCNET_BUCKET_PREFIX=

# Add the variable names declared in your manifests, with empty values.
";

#[derive(Debug, Clone)]
pub struct InitRequest {
    /// The folder of the new network; created when missing.
    pub folder: PathBuf,
    pub dry_run: bool,
}

/// Creates what is missing and refreshes the schemas. Existing files other
/// than the schemas are kept as they are, so `init` is safe to run again.
pub fn init(request: &InitRequest) -> Result<Report, Error> {
    let root =
        std::path::absolute(&request.folder).map_err(Error::io_with("resolve", &request.folder))?;
    if root.exists() && !root.is_dir() {
        return Err(Error::invalid(
            format!("{} is a file, not a folder", root.display()),
            "choose a folder for the network",
        ));
    }
    let mut plan = Plan::new(&root);
    plan.write_new(format!("{SERVERS}/.gitkeep"), "")?;
    plan.write_new(format!("{MANIFESTS}/.gitkeep"), "")?;
    for (name, text) in schema::files() {
        plan.write(format!("{SCHEMA}/{name}"), text)?;
    }
    plan.write_new(".gitignore", ROOT_GITIGNORE)?;
    plan.write_new(".gitattributes", GITATTRIBUTES)?;
    plan.write_new(".env.example", ENV_EXAMPLE)?;

    let mut report = Report::new("init").dry_run(request.dry_run);
    plan.apply(&mut report)?;
    report
        .set_data(&serde_json::json!({ "root": root }))
        .expect("a path always serializes");
    Ok(report)
}
