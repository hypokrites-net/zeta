// Behavior follows zshmodules(1) for zsh/attr and zsh/clone. This file is original.
// See LICENSE.md.
use super::*;
use std::io::Write;

const NAME_MAX: usize = 255;

fn named(cmd: &'static str, message: impl Into<String>) -> Fault {
    Fault {
        builtin: Some(cmd),
        ..Fault::error(message)
    }
}

fn named_io(cmd: &'static str, file: &str, err: io::Error) -> Fault {
    // zsh prints `zsetattr: <file>: <strerror>`. A missing attribute on an
    // ordinary file stays the zeta wording. Linux user.* on a symlink is left
    // as the raw errno (EPERM on write, ENODATA on read) so the system text
    // is what the user sees.
    let message = if err.to_string() == "no such attribute" {
        format!("no such attribute: {file}")
    } else if let Some(text) = platform::xattr_system_error(&err) {
        format!("{file}: {text}")
    } else {
        Fault::path(file, err).message
    };
    named(cmd, message)
}

/// A name with no namespace separator is stored in the user namespace.
fn storage_name(name: &str) -> String {
    if name.contains('.') {
        name.to_string()
    } else {
        format!("user.{name}")
    }
}

fn display_name(stored: &str) -> &str {
    stored.strip_prefix("user.").unwrap_or(stored)
}

fn usage(cmd: &str) -> &'static str {
    match cmd {
        "zgetattr" => "usage: zgetattr [-h] filename attribute [parameter]",
        "zsetattr" => "usage: zsetattr [-h] filename attribute value",
        "zdelattr" => "usage: zdelattr [-h] filename attribute",
        _ => "usage: zlistattr [-h] filename [parameter]",
    }
}

fn options<'a>(cmd: &'static str, args: &'a [Vec<u8>]) -> Result<(bool, &'a [Vec<u8>])> {
    let mut nofollow = false;
    let mut rest = args;
    while let Some((word, tail)) = rest.split_first() {
        if word == b"--" {
            rest = tail;
            break;
        }
        let Some(flags) = word.strip_prefix(b"-") else {
            break;
        };
        if flags.is_empty() {
            break;
        }
        for &flag in flags {
            if flag == b'h' {
                nofollow = true;
            } else {
                return Err(named(cmd, format!("bad option: {}", char::from(flag))));
            }
        }
        rest = tail;
    }
    Ok((nofollow, rest))
}

fn attribute_key(cmd: &'static str, attr: &[u8]) -> Result<String> {
    let name = std::str::from_utf8(attr).map_err(|_| named(cmd, "invalid attribute name"))?;
    if name.is_empty() {
        return Err(named(cmd, "invalid attribute name"));
    }
    let stored = storage_name(name);
    if stored.len() > NAME_MAX || stored.as_bytes().contains(&0) {
        return Err(named(cmd, "attribute name too long"));
    }
    Ok(stored)
}

impl Shell<'_> {
    fn attr_path(&self, cmd: &'static str, file: &[u8]) -> Result<std::path::PathBuf> {
        word::native(file)
            .map(|native| word::file_path(&self.cwd, native))
            .map_err(|e| Fault {
                builtin: Some(cmd),
                ..e
            })
    }

    fn assign_attr(
        &mut self,
        cmd: &'static str,
        name: &[u8],
        data: Data,
        fds: &Descriptors,
    ) -> Result<()> {
        let name = std::str::from_utf8(name).map_err(|_| named(cmd, "invalid parameter name"))?;
        self.assign(name, data, false, fds).map_err(|e| Fault {
            builtin: Some(cmd),
            ..e
        })
    }

    pub(super) fn attr_builtin(
        &mut self,
        cmd: &'static str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let (nofollow, rest) = options(cmd, args)?;
        let follow = !nofollow;
        match cmd {
            "zgetattr" => match rest {
                [file, attr] => self.attr_get(cmd, file, attr, None, follow, fds),
                [file, attr, param] => self.attr_get(cmd, file, attr, Some(param), follow, fds),
                _ => Err(named(cmd, usage(cmd))),
            },
            "zsetattr" => match rest {
                [file, attr, value] => self.attr_set(cmd, file, attr, value, follow),
                _ => Err(named(cmd, usage(cmd))),
            },
            "zdelattr" => match rest {
                [file, attr] => self.attr_delete(cmd, file, attr, follow),
                _ => Err(named(cmd, usage(cmd))),
            },
            _ => match rest {
                [file] => self.attr_list(cmd, file, None, follow, fds),
                [file, param] => self.attr_list(cmd, file, Some(param), follow, fds),
                _ => Err(named(cmd, usage(cmd))),
            },
        }
    }

    fn attr_get(
        &mut self,
        cmd: &'static str,
        file: &[u8],
        attr: &[u8],
        param: Option<&[u8]>,
        follow: bool,
        fds: &Descriptors,
    ) -> Result<i32> {
        let path = self.attr_path(cmd, file)?;
        let key = attribute_key(cmd, attr)?;
        let value = platform::xattr_get(&path, &key, follow)
            .map_err(|e| named_io(cmd, &String::from_utf8_lossy(file), e))?;
        if let Some(param) = param {
            self.assign_attr(cmd, param, Data::Scalar(value), fds)?;
        } else {
            let mut out = platform::file(fds, 1)?;
            out.write_all(&value)?;
            out.write_all(b"\n")?;
        }
        Ok(0)
    }

    fn attr_set(
        &self,
        cmd: &'static str,
        file: &[u8],
        attr: &[u8],
        value: &[u8],
        follow: bool,
    ) -> Result<i32> {
        let path = self.attr_path(cmd, file)?;
        let key = attribute_key(cmd, attr)?;
        platform::xattr_set(&path, &key, value, follow)
            .map_err(|e| named_io(cmd, &String::from_utf8_lossy(file), e))?;
        Ok(0)
    }

    fn attr_delete(
        &self,
        cmd: &'static str,
        file: &[u8],
        attr: &[u8],
        follow: bool,
    ) -> Result<i32> {
        let path = self.attr_path(cmd, file)?;
        let key = attribute_key(cmd, attr)?;
        platform::xattr_remove(&path, &key, follow)
            .map_err(|e| named_io(cmd, &String::from_utf8_lossy(file), e))?;
        Ok(0)
    }

    fn attr_list(
        &mut self,
        cmd: &'static str,
        file: &[u8],
        param: Option<&[u8]>,
        follow: bool,
        fds: &Descriptors,
    ) -> Result<i32> {
        let path = self.attr_path(cmd, file)?;
        let stored = platform::xattr_list(&path, follow)
            .map_err(|e| named_io(cmd, &String::from_utf8_lossy(file), e))?;
        let shown: Vec<Vec<u8>> = stored
            .iter()
            .map(|name| display_name(name).as_bytes().to_vec())
            .collect();
        if let Some(param) = param {
            self.assign_attr(cmd, param, Data::Array(shown), fds)?;
        } else {
            let mut out = platform::file(fds, 1)?;
            for name in shown {
                out.write_all(&name)?;
                out.write_all(b"\n")?;
            }
        }
        Ok(0)
    }

    pub(super) fn clone_builtin(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let _ = fds;
        // Argument errors return before any tty is opened or any process starts.
        let [tty] = args else {
            return Err(named("clone", "usage: clone tty"));
        };
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (self, tty);
            Err(named("clone", "not supported on this system"))
        }
        #[cfg(target_os = "linux")]
        {
            let path = self.attr_path("clone", tty)?;
            platform::clone_tty(&path, &self.cwd)
                .map_err(|e| named_io("clone", &String::from_utf8_lossy(tty), e))?;
            Ok(0)
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod system_error {
    use super::named_io;

    #[test]
    fn eperm_and_enodata_name_the_file_then_the_system_text() {
        let denied = named_io("zsetattr", "link", std::io::Error::from_raw_os_error(1));
        assert_eq!(denied.code, 1);
        assert_eq!(denied.builtin, Some("zsetattr"));
        assert_eq!(denied.message, "link: Operation not permitted");

        let missing = named_io("zgetattr", "link", std::io::Error::from_raw_os_error(61));
        assert_eq!(missing.code, 1);
        assert_eq!(missing.builtin, Some("zgetattr"));
        assert_eq!(missing.message, "link: No data available");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(values: &[&str]) -> Vec<Vec<u8>> {
        values
            .iter()
            .map(|value| value.as_bytes().to_vec())
            .collect()
    }

    #[test]
    fn names_and_boundaries() {
        assert_eq!(storage_name("color"), "user.color");
        assert_eq!(storage_name("other.key"), "other.key");
        assert_eq!(display_name("user.color"), "color");
        assert_eq!(display_name("other.key"), "other.key");
        assert_eq!(attribute_key("zsetattr", b"colour").unwrap(), "user.colour");
        assert_eq!(attribute_key("zsetattr", "é".as_bytes()).unwrap(), "user.é");
        assert_eq!(
            attribute_key("zsetattr", "x".repeat(250).as_bytes())
                .unwrap()
                .len(),
            NAME_MAX
        );
        for invalid in [Vec::new(), vec![0xff], b"a\0b".to_vec(), vec![b'x'; 251]] {
            assert!(attribute_key("zsetattr", &invalid).is_err());
        }
        assert!(attribute_key("zgetattr", format!("a.{}", "x".repeat(253)).as_bytes()).is_ok());
        assert!(attribute_key("zgetattr", format!("a.{}", "x".repeat(254)).as_bytes()).is_err());
    }

    #[test]
    fn attribute_name_tables() {
        for (name, stored) in [
            ("color", "user.color"),
            ("other.key", "other.key"),
            ("", "user."),
        ] {
            assert_eq!(storage_name(name), stored);
        }
        for (stored, shown) in [
            ("user.color", "color"),
            ("other.key", "other.key"),
            ("", ""),
        ] {
            assert_eq!(display_name(stored), shown);
        }
        assert!(attribute_key("zgetattr", b"").is_err());
        assert!(attribute_key("zgetattr", b"unknown.key").is_ok());
    }

    #[test]
    fn option_parsing_stops_at_operands_and_double_dash() {
        let args = words(&["-hh", "--", "-file", "key"]);
        let (nofollow, rest) = options("zgetattr", &args).unwrap();
        assert!(nofollow);
        assert_eq!(rest, &args[2..]);
        let args = words(&["-", "-h"]);
        let (nofollow, rest) = options("zlistattr", &args).unwrap();
        assert!(!nofollow);
        assert_eq!(rest, args);
        let args = words(&["-hx"]);
        let error = options("zdelattr", &args).unwrap_err();
        assert_eq!(error.builtin, Some("zdelattr"));
        assert_eq!(error.message, "bad option: x");
        assert!(options("zsetattr", &[]).unwrap().1.is_empty());
    }

    #[test]
    fn option_empty_input_and_single_flags() {
        assert_eq!(options("zgetattr", &[]).unwrap(), (false, &[][..]));
        for flag in ["-h", "-hh"] {
            let args = words(&[flag, "file"]);
            let (nofollow, rest) = options("zgetattr", &args).unwrap();
            assert!(nofollow);
            assert_eq!(rest, &args[1..]);
        }
        assert!(options("zsetattr", &words(&["-z"])).is_err());
    }

    #[test]
    fn builtin_rejects_bad_arguments_before_io() {
        let dir = tempfile::tempdir().unwrap();
        let mut shell =
            crate::Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        for (cmd, args) in [
            ("zgetattr", words(&["file"])),
            ("zsetattr", words(&["file", "key"])),
            ("zdelattr", words(&[])),
            ("zlistattr", words(&["a", "b", "c"])),
        ] {
            let error = shell
                .shell
                .attr_builtin(cmd, &args, &shell.fds)
                .unwrap_err();
            assert_eq!(error.builtin, Some(cmd));
            assert_eq!(error.message, usage(cmd));
        }
        for args in [words(&[]), words(&["a", "b"])] {
            let error = shell.shell.clone_builtin(&args, &shell.fds).unwrap_err();
            assert_eq!(error.builtin, Some("clone"));
            assert_eq!(error.message, "usage: clone tty");
        }
    }
}
