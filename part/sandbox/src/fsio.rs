use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::Path;

pub fn read_file_no_follow(path: &Path) -> std::io::Result<String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    let mut content = String::new();
    file.read_to_string(&mut content)?;
    Ok(content)
}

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
        let fresh = dir.join("fresh.txt");
        write_file_no_follow(&fresh, b"hello").unwrap();
        assert_eq!(fs::read_to_string(&fresh).unwrap(), "hello");
        write_file_no_follow(&fresh, b"again").unwrap();
        assert_eq!(fs::read_to_string(&fresh).unwrap(), "again");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_to_read_through_a_symlink() {
        let dir = std::env::temp_dir().join(format!("tipple-fsio-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let outside = dir.join("secret.txt");
        fs::write(&outside, "secret").unwrap();
        #[cfg(unix)]
        {
            let link = dir.join("link.txt");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            let err = read_file_no_follow(&link).unwrap_err();
            assert_eq!(err.raw_os_error(), Some(libc::ELOOP));
        }
        let plain = dir.join("plain.txt");
        fs::write(&plain, "plain").unwrap();
        assert_eq!(read_file_no_follow(&plain).unwrap(), "plain");
        let _ = fs::remove_dir_all(&dir);
    }
}
