
use engine::closed_tables::{AGENT_REFERENCE, agent_reference};

fn main() -> std::io::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let doc = std::fs::read_to_string(root.join(AGENT_REFERENCE))?;
    for (path, text) in [
        (
            engine::closed_tables::MODULE,
            engine::closed_tables::module(),
        ),
        (engine::closed_tables::TYPES, engine::closed_tables::types()),
        (
            AGENT_REFERENCE,
            agent_reference(&doc).map_err(std::io::Error::other)?,
        ),
    ] {
        std::fs::write(root.join(path), text)?;
        println!("{path}");
    }
    Ok(())
}
