use super::*;

/// The public-URL gate for the Git check, an allowlist: `https://`, no
/// credentials, query, fragment, escape or port, and a host that is a
/// registered-shaped DNS name — lowercase letters, digits and hyphens in
/// 1..=63-byte labels, at least two labels, no empty label (so no trailing
/// dot), and a final label of letters only. That last rule is what makes
/// every numeric spelling of an address (decimal, hex, octal, short
/// dotted) a refusal: no such spelling ends in a letters-only label. Local
/// and private suffixes are refused by name. The text of every refusal is
/// fixed and echoes nothing the caller sent or the network said.
/// `app_source::SelectedGitSource::check_url` re-proves the shape; the
/// resolution check in [`vet_resolved_host`] is the network-class half.
pub(in crate::daemon) fn check_git_url_public(url: &str) -> Result<()> {
    const REFUSED: &str = "git check refuses this URL; name a public https repository";
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| Error::rejected("git check admits https:// URLs only"))?;
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty()
        || authority
            .bytes()
            .any(|b| !(b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-')))
    {
        return Err(Error::rejected(REFUSED));
    }
    // Anything else in the URL that is not a plain path is refused.
    if rest.contains(['?', '#', '@', '%', '\\']) {
        return Err(Error::rejected(REFUSED));
    }
    let labels: Vec<&str> = authority.split('.').collect();
    let tld = labels.last().copied().unwrap_or_default();
    let label_ok =
        |l: &&str| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-');
    if labels.len() < 2
        || !labels.iter().all(label_ok)
        || tld.len() < 2
        || !tld.bytes().all(|b| b.is_ascii_lowercase())
        || matches!(
            tld,
            "localhost"
                | "local"
                | "localdomain"
                | "internal"
                | "lan"
                | "home"
                | "arpa"
                | "corp"
                | "intranet"
                | "private"
        )
    {
        return Err(Error::rejected(REFUSED));
    }
    Ok(())
}

/// The one vet every route that fetches a Git source applies before git
/// runs: the Explorer's check and the CLI-facing install, install-check,
/// upgrade and upgrade-check. An absolute local path or `builtin:` id is not a network
/// source and passes through to its own checks; anything else must pass
/// the same public-https allowlist and resolved-host vet as the check.
pub(in crate::daemon) fn vet_remote_source(source: &str) -> Result<()> {
    // `builtin:<id>` is the embedded bundle, resolved without a network.
    if std::path::Path::new(source).is_absolute() || source.starts_with("builtin:") {
        return Ok(());
    }
    check_git_url_public(source)?;
    vet_resolved_host(source)
}

/// Resolve the vetted host now and refuse any non-public address, so a
/// public-looking name that points inside is refused before git runs.
/// This narrows but cannot close DNS rebinding (git resolves again when
/// it connects); the check is operator-only and read-only, and the
/// install itself is pinned by the digest the operator reviews.
pub(in crate::daemon) fn vet_resolved_host(url: &str) -> Result<()> {
    use std::net::ToSocketAddrs;
    let host = url
        .strip_prefix("https://")
        .and_then(|r| r.split('/').next())
        .unwrap_or_default();
    let addrs: Vec<_> = (host, 443u16)
        .to_socket_addrs()
        .map_err(|_| Error::rejected("the repository host could not be resolved"))?
        .collect();
    if addrs.is_empty() || addrs.iter().any(|a| !public_ip(a.ip())) {
        return Err(Error::rejected(
            "git check refuses this URL; name a public https repository",
        ));
    }
    Ok(())
}

/// Globally routable unicast only: not loopback, private, link-local,
/// CGNAT, documentation, benchmarking, multicast, reserved or unspecified.
fn public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_unspecified()
                || v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_multicast()
                || v.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || (o[0] == 198 && (18..=19).contains(&o[1]))
                || o[0] >= 240)
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(v4));
            }
            let s = v.segments();
            !(v.is_unspecified()
                || v.is_loopback()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] == 0x2001 && s[1] == 0x0db8)
                || (s[0] == 0x0064 && s[1] == 0xff9b))
        }
    }
}

/// Resolve `ref` to a 40-hex commit through `git ls-remote` — the one
/// place a caller-chosen ref touches the network, bounded by
/// `app_source`'s env-scrubbed `git_step`.
pub(super) fn resolve_git_commit(url: &str, git_ref: &str) -> Result<String> {
    if git_ref.len() > 128
        || !git_ref
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/' | b'.'))
    {
        return Err(Error::rejected(
            "git_ref must be a branch, tag or HEAD name",
        ));
    }
    // ls-remote resolves refs/tags/*, refs/heads/* and HEAD. A 40-hex
    // commit answers itself under HEAD only when it is the tip.
    let tmp = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let out = crate::issue::app_source::ls_remote(tmp.path(), url, git_ref)?;
    Ok(out)
}
