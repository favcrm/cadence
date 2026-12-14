use super::issuer::{require_trusted_issuer, AccessIngress};
use super::login::{field, timestamp};
use super::{
    id, now, origin, reject, token, ChildSource, Enrollment, EnrollmentInfo, EnrollmentSource,
    ALLOW_TEST_HTTP, CONTINUITY_RECORD, MAX_RESPONSE, RECORD, VERSION,
};
use crate::remote_result_outbox::DestinationPin;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sealed {
    pub(super) record: Enrollment,
    pub(super) checksum: String,
}
pub(super) fn checksum(record: &Enrollment) -> Result<String> {
    let bytes = serde_json::to_vec(record).map_err(|_| reject("Invalid hosted enrollment"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
pub(super) fn private_dir(dir: &Path, create: bool) -> Result<()> {
    if !dir.is_absolute() {
        return Err(reject("Enrollment directory must be absolute"));
    }
    if create && !dir.exists() {
        // Inside the consolidated home this creates the home root and the
        // config root above it 0700; elsewhere it is the plain
        // `create_dir_all` this writer had.
        crate::home::create_home_dir(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(reject("Enrollment directory must be owned and mode 0700"));
    }
    Ok(())
}

pub(super) fn lock(dir: &Path, exclusive: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join("enrollment.lock"))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(reject("Enrollment lock must be a private owned file"));
    }
    let kind = if exclusive {
        libc::LOCK_EX
    } else {
        libc::LOCK_SH
    };
    if unsafe { libc::flock(file.as_raw_fd(), kind) } != 0 {
        return Err(reject("Unable to lock enrollment"));
    }
    Ok(file)
}
pub(super) fn read_locked(dir: &Path) -> Result<Enrollment> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(RECORD))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(reject("Enrollment record must be a private owned file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_RESPONSE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(reject("Enrollment record too large"));
    }
    let sealed: Sealed =
        serde_json::from_slice(&bytes).map_err(|_| reject("Invalid enrollment record"))?;
    if checksum(&sealed.record)? != sealed.checksum {
        return Err(reject("Enrollment record checksum mismatch"));
    }
    Ok(sealed.record)
}
pub fn with_current<T>(
    dir: &Path,
    pin: &DestinationPin,
    send: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
    private_dir(dir, false)?;
    let _guard = lock(dir, false)?;
    let record = read_locked(dir)?;
    require_trusted_issuer(dir, &record.issuer)?;
    record.valid(now()?)?;
    record.with_pin(pin, send)?
}
/// Check the record. Re-enrolling in a directory with continuity state would spend a
/// consent and then refuse, because that state belongs to the old child, so say so first.
pub(super) fn valid_for_continuity(dir: &Path, enrollment: &Enrollment) -> Result<()> {
    enrollment.valid(now()?).map_err(|error| {
        if fs::symlink_metadata(dir.join(CONTINUITY_RECORD)).is_ok() {
            reject(
                "Hosted enrollment is invalid or expired and this directory has continuity \
                 state; repeat `browser` with owner consent in a new private enrollment directory",
            )
        } else {
            error
        }
    })
}

pub fn current(dir: &Path) -> Result<EnrollmentInfo> {
    private_dir(dir, false)?;
    let _guard = lock(dir, false)?;
    let record = read_locked(dir)?;
    require_trusted_issuer(dir, &record.issuer)?;
    valid_for_continuity(dir, &record)?;
    Ok(record.info())
}
/// Explicit renewal uses the previously stored service credential. The issuer
/// re-verifies its current owner, organization, audience, scope and revocation.
pub fn renew(dir: &Path) -> Result<EnrollmentInfo> {
    private_dir(dir, false)?;
    let _guard = lock(dir, true)?;
    let prior = read_locked(dir)?;
    if prior.source == EnrollmentSource::Browser {
        return Err(reject(
            "Browser enrollment cannot renew; run remote enrollment browser again",
        ));
    }
    let service_token = prior
        .service_token
        .as_deref()
        .ok_or_else(|| reject("Missing service credential"))?;
    enroll_locked(
        &prior.issuer,
        &prior.organization_id,
        &prior.audience,
        &prior.client_agent_id,
        service_token,
        dir,
    )
}
pub fn remove(dir: &Path) -> Result<()> {
    private_dir(dir, false)?;
    let _guard = lock(dir, true)?;
    let path = dir.join(RECORD);
    let _ = read_locked(dir)?;
    let continuity = dir.join(CONTINUITY_RECORD);
    match fs::symlink_metadata(&continuity) {
        Ok(meta) => {
            if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } {
                return Err(reject("Hosted continuity path is not a private owned file"));
            }
            fs::remove_file(continuity)?;
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    fs::remove_file(path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}
fn save_locked(dir: &Path, record: &Enrollment) -> Result<()> {
    if dir.join(RECORD).exists() {
        let prior = read_locked(dir)?;
        if prior.issuer != record.issuer
            || prior.organization_id != record.organization_id
            || prior.audience != record.audience
            || prior.client_agent_id != record.client_agent_id
        {
            return Err(reject(
                "Enrollment destination changed; remove the old record explicitly",
            ));
        }
    }
    let sealed = Sealed {
        record: record.clone(),
        checksum: checksum(record)?,
    };
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    temp.write_all(&serde_json::to_vec(&sealed).map_err(|_| reject("Invalid enrollment"))?)?;
    temp.as_file().sync_all()?;
    temp.persist(dir.join(RECORD))
        .map_err(|_| reject("Unable to save enrollment"))?;
    File::open(dir)?.sync_all()?;
    Ok(())
}
#[cfg(test)]
pub(super) fn save(dir: &Path, record: &Enrollment) -> Result<()> {
    private_dir(dir, true)?;
    let _guard = lock(dir, true)?;
    save_locked(dir, record)
}

fn enrollment_unknown(dir: &Path, org: &str) -> Error {
    Error::unknown(format!(
        "hosted enrollment outcome is unknown for workspace {org}; inspect the original \
         enrollment directory {} and consult the issuer owner before retrying. \
         A one-time credential may have been issued and its secret may not be recoverable",
        dir.display()
    ))
}

fn enrollment_error(error: Error, dir: &Path, org: &str) -> Error {
    if error.kind() == "unknown" {
        enrollment_unknown(dir, org)
    } else {
        error
    }
}

pub(super) fn post(issuer: &str, path: &str, bearer: &str, body: Value) -> Result<Value> {
    post_with_access(issuer, path, bearer, body, None)
}

pub(super) fn post_with_access(
    issuer: &str,
    path: &str,
    bearer: &str,
    body: Value,
    access: Option<&AccessIngress>,
) -> Result<Value> {
    if access.is_some() && path != "/v1/hosted-cadence/enroll" {
        return Err(reject("Hosted Access ingress path refused"));
    }
    if access.is_some() {
        origin(issuer, ALLOW_TEST_HTTP)?;
    }
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .build();
    let mut request = ureq::Agent::new_with_config(config)
        .post(format!("{issuer}{path}"))
        .header("Authorization", format!("Bearer {bearer}"));
    if let Some(access) = access {
        if access.issuer != issuer {
            return Err(reject("Hosted Access ingress issuer changed"));
        }
        request = request
            .header("CF-Access-Client-Id", &access.client_id)
            .header("CF-Access-Client-Secret", &access.client_secret);
    }
    let response = request
        .send_json(body)
        .map_err(|_| Error::unknown("issuer enrollment outcome is unknown"))?;
    if response.status() != 200 {
        return Err(if (400..500).contains(&response.status().as_u16()) {
            reject("Issuer refused hosted enrollment")
        } else {
            Error::unknown("issuer enrollment outcome is unknown")
        });
    }
    let mut body = response.into_body();
    let mut bytes = Vec::new();
    body.as_reader()
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::unknown("issuer enrollment response was interrupted"))?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(Error::unknown(
            "issuer enrollment response exceeded its bound",
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| Error::unknown("issuer enrollment response was unusable"))
}

/// Bootstrap only against an explicitly trusted issuer origin. The `hcs_` service
/// token is read by the CLI from protected stdin, never from an argv or outbox row.
pub fn enroll(
    issuer: &str,
    org: &str,
    audience: &str,
    client_agent: &str,
    service_token: &str,
    dir: &Path,
) -> Result<EnrollmentInfo> {
    let issuer = origin(issuer, ALLOW_TEST_HTTP)?;
    let audience = origin(audience, ALLOW_TEST_HTTP)?;
    if !id(org) || !id(client_agent) || !token(service_token, "hcs_") {
        return Err(reject("Invalid hosted enrollment request"));
    }
    private_dir(dir, false)?;
    let _guard = lock(dir, true)?;
    enroll_locked(&issuer, org, &audience, client_agent, service_token, dir)
}

fn enroll_locked(
    issuer: &str,
    org: &str,
    audience: &str,
    client_agent: &str,
    service_token: &str,
    dir: &Path,
) -> Result<EnrollmentInfo> {
    require_trusted_issuer(dir, issuer)?;
    let requested = ["bridge.enroll", "results.submit"];
    let exchange = post(
        issuer,
        "/v1/hosted-cadence/service/exchange",
        service_token,
        json!({"version":VERSION,"organization_id":org,"audience":audience,
            "requested_capabilities":requested}),
    )
    .map_err(|error| enrollment_error(error, dir, org))?;
    let at = now().map_err(|_| enrollment_unknown(dir, org))?;
    let principal = &exchange["principal"];
    let bridge = &exchange["credential"];
    let valid = (|| -> Result<bool> {
        Ok(field(&exchange, "version")? == VERSION
            && field(&exchange, "organization_id")? == org
            && field(&exchange, "audience")? == audience
            && field(principal, "kind")? == "service"
            && field(principal, "current_role")? == "member"
            && id(field(principal, "subject_id")?)
            && id(field(principal, "provisioned_by")?)
            && exchange["capabilities"] == json!(requested)
            && field(bridge, "token_type")? == "Bearer"
            && field(bridge, "renewal")? == "reexchange"
            && token(field(bridge, "access_token")?, "hct_")
            && id(field(bridge, "credential_id")?)
            && timestamp(bridge, "issued_at")? <= at
            && timestamp(bridge, "expires_at")? > at
            && timestamp(bridge, "expires_at")? - timestamp(bridge, "issued_at")? <= 300)
    })()
    .map_err(|_| enrollment_unknown(dir, org))?;
    if !valid {
        return Err(enrollment_unknown(dir, org));
    }
    enroll_child_locked(
        issuer,
        org,
        audience,
        client_agent,
        dir,
        &exchange,
        ChildSource::Service(service_token),
    )
}

pub(super) fn enroll_child_locked(
    issuer: &str,
    org: &str,
    audience: &str,
    client_agent: &str,
    dir: &Path,
    grant: &Value,
    source: ChildSource<'_>,
) -> Result<EnrollmentInfo> {
    let bridge = &grant["credential"];
    let path = match source {
        ChildSource::Service(_) => "/v1/hosted-cadence/service/enroll",
        ChildSource::Browser(_) => "/v1/hosted-cadence/enroll",
    };
    let access = match source {
        ChildSource::Service(_) => None,
        ChildSource::Browser(access) => access,
    };
    let enrollment = post_with_access(
        issuer,
        path,
        field(bridge, "access_token")?,
        json!({"version":VERSION,"organization_id":org,"audience":audience,
            "client_label":"Cadence local team", "agents":[{
                "client_agent_id":client_agent,"role":"implementer",
            "requested_capabilities":["results.submit"]}]}),
        access,
    )
    .map_err(|error| enrollment_error(error, dir, org))?;
    (|| -> Result<EnrollmentInfo> {
        let enrolled_at = now()?;
        let agents = enrollment["agents"]
            .as_array()
            .ok_or_else(|| reject("Invalid issuer enrollment"))?;
        if agents.len() != 1 {
            return Err(reject("Invalid issuer enrollment"));
        }
        let child = &agents[0];
        let child_credential = &child["credential"];
        let record = Enrollment {
            version: field(&enrollment, "version")?.into(),
            issuer: issuer.to_owned(),
            organization_id: field(&enrollment, "organization_id")?.into(),
            audience: field(&enrollment, "audience")?.into(),
            subject_id: field(child, "principal_subject_id")?.into(),
            bridge_id: field(&enrollment, "bridge_id")?.into(),
            agent_id: field(child, "agent_id")?.into(),
            client_agent_id: field(child, "client_agent_id")?.into(),
            credential_id: field(child_credential, "credential_id")?.into(),
            role: field(child, "role")?.into(),
            capabilities: serde_json::from_value(child["capabilities"].clone())
                .map_err(|_| reject("Invalid child capabilities"))?,
            expires_at: timestamp(child_credential, "expires_at")?,
            child_token: field(child_credential, "access_token")?.into(),
            source: match source {
                ChildSource::Service(_) => EnrollmentSource::Service,
                ChildSource::Browser(_) => EnrollmentSource::Browser,
            },
            service_token: match source {
                ChildSource::Service(credential) => Some(credential.to_owned()),
                ChildSource::Browser(_) => None,
            },
        };
        if record.organization_id != org
            || record.audience != audience
            || record.subject_id != field(&grant["principal"], "subject_id")?
            || record.client_agent_id != client_agent
            || field(child, "organization_id")? != org
            || field(child, "audience")? != audience
            || field(child, "bridge_id")? != record.bridge_id
            || field(child_credential, "token_type")? != "Bearer"
            || field(child_credential, "renewal")? != "reexchange"
            || timestamp(child_credential, "issued_at")? > enrolled_at
            || record.expires_at <= enrolled_at
            || record.expires_at - timestamp(child_credential, "issued_at")? > 300
            || record.expires_at > timestamp(bridge, "expires_at")?
            || record.credential_id == field(bridge, "credential_id")?
            || record.child_token == field(bridge, "access_token")?
        {
            return Err(reject("Issuer child did not match bridge grant"));
        }
        record.valid(now()?)?;
        require_trusted_issuer(dir, &record.issuer)?;
        save_locked(dir, &record)?;
        Ok(record.info())
    })()
    .map_err(|_| enrollment_unknown(dir, org))
}
