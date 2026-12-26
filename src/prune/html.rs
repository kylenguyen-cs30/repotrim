/// HTML has no executable bodies to strip; markup is kept as written.
pub fn prune(source: &str) -> String {
    source.to_string()
}
