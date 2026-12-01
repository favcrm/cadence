//! GitHub checkout identity and commit statuses.

mod status;

pub use status::{post_qa_verdict, QaVerdict};

/// `owner/repo` of an `origin` URL on exactly `github.com` (or
/// `ssh.github.com` over ssh): `git@github.com:o/r`, `ssh://git@github.com[:port]/o/r`,
/// `https://[cred@]github.com/o/r`, with or without `.git`. Other hosts and
/// malformed paths return `None`.
pub fn origin_slug(url: &str) -> Option<&str> {
    let url = url.trim();
    let path = if let Some((_, path)) = url
        .strip_prefix("git@")
        .and_then(|ssh| ssh.split_once(':'))
        .filter(|(host, _)| host.eq_ignore_ascii_case("github.com"))
    {
        path
    } else {
        let (scheme, rest) = url.split_once("://")?;
        let (authority, path) = rest.split_once('/')?;
        let hostport = if let Some((userinfo, hostport)) = authority.split_once('@') {
            // Raw delimiters can end an authority. Git also percent-decodes SSH
            // userinfo before locating the path, so escapes there can move that
            // boundary; escapes that leave it intact are unambiguous.
            let ambiguous = if scheme == "ssh" {
                !ssh_userinfo_is_unambiguous(userinfo)
            } else {
                userinfo
                    .bytes()
                    .any(|b| b.is_ascii_control() || b" ?#\\".contains(&b))
            };
            if ambiguous {
                return None;
            }
            hostport
        } else {
            authority
        };
        let (host, port) = hostport
            .split_once(':')
            .map_or((hostport, None), |(h, p)| (h, Some(p)));
        if port.is_some_and(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
            return None;
        }
        let allowed = match scheme {
            "https" => host.eq_ignore_ascii_case("github.com"),
            "ssh" => {
                host.eq_ignore_ascii_case("github.com")
                    || host.eq_ignore_ascii_case("ssh.github.com")
            }
            _ => false,
        };
        if !allowed {
            return None;
        }
        path
    };
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    let ok = |s: &str| {
        !matches!(s, "" | "." | "..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    (ok(owner) && ok(repo)).then_some(path)
}

/// Git percent-decodes SSH userinfo before locating the authority boundary.
/// Refuse escapes that could move it; escapes that leave the host and path
/// intact, and invalid escapes Git keeps literal, are unambiguous.
fn ssh_userinfo_is_unambiguous(userinfo: &str) -> bool {
    let bytes = userinfo.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'%' {
            let decoded = bytes.get(index + 1..index + 3).and_then(|pair| {
                let high = (pair[0] as char).to_digit(16)?;
                let low = (pair[1] as char).to_digit(16)?;
                u8::try_from(high * 16 + low).ok()
            });
            if let Some(decoded) = decoded {
                if decoded.is_ascii_control()
                    || matches!(decoded, b' ' | b'/' | b'@' | b'?' | b'#' | b'\\')
                {
                    return false;
                }
                index += 3;
                continue;
            }
        } else if byte.is_ascii_control() || matches!(byte, b' ' | b'?' | b'#' | b'\\') {
            return false;
        }
        index += 1;
    }
    true
}
