// Display-only normalization. Keep original source paths/IDs for filesystem IO.
pub fn display(value: &str) -> String {
    #[cfg(windows)]
    {
        // launcher-core serializes canonical paths with forward slashes. Restore
        // native separators before dunce parses the verbatim disk prefix.
        let native = value.replace('/', "\\");
        dunce::simplified(std::path::Path::new(&native))
            .to_string_lossy()
            .into_owned()
    }
    #[cfg(not(windows))]
    {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_path_is_unchanged() {
        let value = if cfg!(windows) {
            r"C:\Users\Dylan\Prism"
        } else {
            "/home/dylan/Prism"
        };
        assert_eq!(display(value), value);
    }

    #[cfg(windows)]
    #[test]
    fn imported_verbatim_disk_is_readable_without_changing_source() {
        let source = "//?/C:/Users/Dylan/Prism/instances/Winter";
        assert_eq!(display(source), r"C:\Users\Dylan\Prism\instances\Winter");
        assert_eq!(source, "//?/C:/Users/Dylan/Prism/instances/Winter");
        assert_eq!(
            display(r"\\?\C:\Users\Dylan\Prism"),
            r"C:\Users\Dylan\Prism"
        );
    }

    #[cfg(windows)]
    #[test]
    fn network_paths_keep_their_share() {
        assert_eq!(display("//server/share/Prism"), r"\\server\share\Prism");
    }

    #[cfg(not(windows))]
    #[test]
    fn unix_backslash_filename_is_not_rewritten() {
        assert_eq!(display(r"/home/dylan/pack\name"), r"/home/dylan/pack\name");
    }
}
