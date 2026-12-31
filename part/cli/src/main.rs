use tipple_core::protocol::Hello;

fn main() {
    let hello = Hello::current();
    println!(
        "{} (protocol v{})",
        tipple_core::version_string(),
        hello.protocol_version
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_links_protocol() {
        assert_eq!(Hello::current().protocol_version, 1);
    }
}
