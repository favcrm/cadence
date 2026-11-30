//! Repo-free claim custody, kept outside the rollback-compatible assignment ledger.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Custody {
    pub issue: String,
    pub subject: String,
    pub issuer: Option<String>,
    pub audience: String,
    pub profile: String,
    pub kind: String,
    pub key: String,
    pub create_pending: bool,
    pub create_sent: bool,
    pub assignment: Option<String>,
    pub generation: Option<u64>,
    pub claim: Option<String>,
}

type Records = BTreeMap<String, Custody>;
const MAX_CUSTODY_BYTES: usize = 1024 * 1024;

fn load(dir: &Path, org: &str) -> Result<Records> {
    let path = dir.join(format!("repo-free-{org}.json"));
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Records::new()),
        Err(error) => return Err(error.into()),
    };
    if !meta.is_file() || meta.file_type().is_symlink() || meta.mode() & 0o077 != 0 {
        return Err(Error::rejected(
            "repo-free custody must be a private regular file",
        ));
    }
    if meta.len() > MAX_CUSTODY_BYTES as u64 {
        return Err(Error::rejected(
            "repo-free custody exceeds its storage limit",
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_CUSTODY_BYTES as u64)
        .read_to_end(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::rejected("repo-free custody is unreadable"))
}

fn save(dir: &Path, org: &str, records: &Records) -> Result<()> {
    let path = dir.join(format!("repo-free-{org}.json"));
    let tmp = dir.join(format!(".repo-free-{org}.tmp"));
    let bytes = serde_json::to_vec(records).map_err(|e| Error::internal(e.to_string()))?;
    if bytes.len() > MAX_CUSTODY_BYTES {
        return Err(Error::rejected(
            "repo-free custody exceeds its storage limit",
        ));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(tmp, path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

impl<H: CoordHttp> Coordinator<H> {
    fn repo_free_read<T>(&self, f: impl FnOnce(&Records) -> Result<T>) -> Result<T> {
        let _lock = remote_cli::assignment_coordination_lock(
            &self.ledger,
            remote_cli::AssignmentCoordinationLock::Ledger,
            Instant::now() + Duration::from_secs(5),
        )?;
        f(&load(&self.ledger, &self.org_id)?)
    }
    fn repo_free_write<T>(&self, f: impl FnOnce(&mut Records) -> Result<T>) -> Result<T> {
        let _lock = remote_cli::assignment_coordination_lock(
            &self.ledger,
            remote_cli::AssignmentCoordinationLock::Ledger,
            Instant::now() + Duration::from_secs(5),
        )?;
        let mut records = load(&self.ledger, &self.org_id)?;
        let out = f(&mut records)?;
        save(&self.ledger, &self.org_id, &records)?;
        Ok(out)
    }
    pub(super) fn repo_free_pending(&self, issue: &str) -> Result<bool> {
        self.repo_free_read(|records| Ok(records.get(issue).is_some_and(|r| r.create_pending)))
    }
    pub(super) fn repo_free_for_assignment(&self, assignment: &str) -> Result<Option<Custody>> {
        self.repo_free_read(|records| {
            Ok(records
                .values()
                .find(|r| r.assignment.as_deref() == Some(assignment))
                .cloned())
        })
    }
    pub(super) fn repo_free_remove(&self, issue: &str) -> Result<()> {
        self.repo_free_write(|records| {
            records.remove(issue);
            Ok(())
        })
    }
    pub(super) fn repo_free_retire(&self, record: &Custody) -> Result<()> {
        self.repo_free_write(|records| {
            if records
                .get(&record.issue)
                .is_some_and(|current| current.key == record.key)
            {
                records.remove(&record.issue);
            }
            Ok(())
        })
    }
    pub(super) fn repo_free_store(&self, record: &Custody) -> Result<()> {
        self.repo_free_write(|records| {
            records.insert(record.issue.clone(), record.clone());
            Ok(())
        })
    }
    pub(super) fn repo_free_issue(&self, issue: &str) -> Result<Option<Custody>> {
        self.repo_free_read(|records| Ok(records.get(issue).cloned()))
    }
}
