use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::Path;

pub fn write_file_no_follow(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    file.write_all(content)?;
    file.flush()
}

pub fn read_file_no_follow(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    let mut buffer = Vec::new();
    file.read_to_end(&mut buffer)?;
    Ok(buffer)
}

pub fn read_to_string_no_follow(path: &Path) -> std::io::Result<String> {
    let bytes = read_file_no_follow(path)?;
    String::from_utf8(bytes).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "stream did not contain valid UTF-8",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn refuses_to_follow_a_symlink() {
        let dir = std::env::temp_dir().join(format!("tipple-fsio-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let outside = dir.join("outside.txt");
        fs::write(&outside, "original").unwrap();
        #[cfg(unix)]
        {
            let link = dir.join("link.txt");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            let err = write_file_no_follow(&link, b"replaced").unwrap_err();
            assert_eq!(err.raw_os_error(), Some(libc::ELOOP));
            assert_eq!(fs::read_to_string(&outside).unwrap(), "original");
        }
        let text = dir.join("text.txt");
        fs::write(&text, "hello").unwrap();
        assert_eq!(read_to_string_no_follow(&text).unwrap(), "hello");
        #[cfg(unix)]
        {
            let link = dir.join("text-link.txt");
            std::os::unix::fs::symlink(&text, &link).unwrap();
            let err = read_to_string_no_follow(&link).unwrap_err();
            assert_eq!(err.raw_os_error(), Some(libc::ELOOP));
        }
        let fresh = dir.join("fresh.txt");
        write_file_no_follow(&fresh, b"hello").unwrap();
        assert_eq!(fs::read_to_string(&fresh).unwrap(), "hello");
        write_file_no_follow(&fresh, b"again").unwrap();
        assert_eq!(fs::read_to_string(&fresh).unwrap(), "again");
        assert_eq!(read_file_no_follow(&fresh).unwrap(), b"again");
        #[cfg(unix)]
        {
            let link = dir.join("link-back.txt");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            let err = read_file_no_follow(&link).unwrap_err();
            assert_eq!(err.raw_os_error(), Some(libc::ELOOP));
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
