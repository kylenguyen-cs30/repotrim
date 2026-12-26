/// CSS has no executable bodies to strip; stylesheets are kept as written.
pub fn prune(source: &str) -> String {
    source.to_string()
}
