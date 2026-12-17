use rusqlite::{Connection, OptionalExtension, Transaction};

use crate::error::{Error, Result};

/// The shared read+DML surface a `Store` helper may use — implemented by
/// the read/owner `Connection` (and `Transaction`, which `Deref`s to it)
/// and by the business [`WriteTxn`] facade, so a `*.._in(conn, …)` helper
/// runs on a read guard, inside an open `Transaction`, or inside a sealed
/// business callback through one signature. Crucially it exposes **no
/// tx-boundary and no `&Connection` accessor** — the business facade
/// cannot reach a `Connection`/`Transaction`/`commit`/`rollback`, only
/// the read/DML verbs below. The authorizer still denies a boundary or
/// DDL the SQL text sneaks in at `phase=Callback`.
/// The restricted connection surface every read-guard and write-facade
/// shares: the `Connection`/`Transaction` DML+query verbs under their
/// rusqlite names, plus collecting helpers (`query_vec`)
/// that keep the `Statement` borrow local so no `Statement` escapes a
/// callback. Methods are generic over `rusqlite::Params`, so `params!`,
/// `[]`, `[x]` and `params_from_iter` all work unchanged — the trait is
/// used as `&impl StoreConn`, never `&dyn`.
///
/// `WriteTxn` additionally provides `execute`/`execute_batch`/`query_row`
/// inherent wrappers that flatten errors for prose callers; `StoreConn`
/// is how a business `*_in` helper written once runs on a read guard, a
/// live `Transaction`, and the sealed write facade alike.
#[doc(hidden)]
pub trait StoreConn {
    fn execute(&self, sql: &str, params: impl rusqlite::Params) -> rusqlite::Result<usize>;
    fn execute_batch(&self, sql: &str) -> rusqlite::Result<()>;
    fn query_row<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T>;
    /// `query_row` + `optional()` folded in — `Ok(None)` on no rows.
    fn query_opt<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Option<T>>;
    /// `query_map` collected to a `Vec` — the `Statement` borrow stays
    /// inside the impl so none escapes a callback.
    fn query_vec<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Vec<T>>;
    fn last_insert_rowid(&self) -> i64;
    fn changes(&self) -> u64;
}

/// Implement `StoreConn` for a type that derefs to a `&Connection`
/// (`Connection`, `MutexGuard`, owner fixtures) — or a `&Transaction`
/// (`Transaction`, `WriteTxn` via its `tx`). `|$g| expr` yields the
/// `&Connection`/`&Transaction` to call the matching inherent verb on.
macro_rules! storeconn_impl {
    ($t:ty, |$g:ident| -> $ret:ty { $get:expr }) => {
        impl StoreConn for $t {
            fn execute(&self, sql: &str, params: impl rusqlite::Params) -> rusqlite::Result<usize> {
                let $g = self;
                ($get).execute(sql, params)
            }
            fn execute_batch(&self, sql: &str) -> rusqlite::Result<()> {
                let $g = self;
                ($get).execute_batch(sql)
            }
            fn query_row<T>(
                &self,
                sql: &str,
                params: impl rusqlite::Params,
                f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
            ) -> rusqlite::Result<T> {
                let $g = self;
                ($get).query_row(sql, params, f)
            }
            fn query_opt<T>(
                &self,
                sql: &str,
                params: impl rusqlite::Params,
                f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
            ) -> rusqlite::Result<Option<T>> {
                let $g = self;
                ($get).query_row(sql, params, f).optional()
            }
            fn query_vec<T>(
                &self,
                sql: &str,
                params: impl rusqlite::Params,
                f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
            ) -> rusqlite::Result<Vec<T>> {
                let $g = self;
                ($get).prepare(sql)?.query_map(params, f)?.collect()
            }
            fn last_insert_rowid(&self) -> i64 {
                let $g = self;
                ($get).last_insert_rowid()
            }
            fn changes(&self) -> u64 {
                let $g = self;
                ($get).changes()
            }
        }
    };
}

// Every impl resolves the getter to a `&Connection` and calls
// `Connection`'s inherent verbs — never the trait's same-named methods,
// which would recurse. `Transaction`/`WriteTxn` deref to `Connection`.
storeconn_impl!(Connection, |g| -> &Connection { g });
storeconn_impl!(Transaction<'_>, |g| -> &Connection { &**g });
storeconn_impl!(std::sync::MutexGuard<'_, Connection>, |g| -> &Connection {
    &**g
});
storeconn_impl!(WriteTxn<'_>, |g| -> &Connection { &**g.tx });

// Concrete `&`/`&mut`/guard/WriteTxn reference impls — each resolves to
// a `&Connection` so `Connection`'s inherent verbs run once (no trait
// recursion, no inherent-return-type mismatch). `conn`/`tx`/`&conn`/`&tx`
// at a `*_in(&impl StoreConn)` call site match one of these shapes.
storeconn_impl!(&Connection, |g| -> &Connection { *g });
storeconn_impl!(&mut Connection, |g| -> &Connection { &**g });
storeconn_impl!(&&Connection, |g| -> &Connection { **g });
storeconn_impl!(&&mut Connection, |g| -> &Connection { &***g });
storeconn_impl!(&std::sync::MutexGuard<'_, Connection>, |g| -> &Connection {
    &***g
});
storeconn_impl!(
    &mut std::sync::MutexGuard<'_, Connection>,
    |g| -> &Connection { &***g }
);
storeconn_impl!(
    &&std::sync::MutexGuard<'_, Connection>,
    |g| -> &Connection { &****g }
);
storeconn_impl!(
    &&mut std::sync::MutexGuard<'_, Connection>,
    |g| -> &Connection { &****g }
);
storeconn_impl!(&Transaction<'_>, |g| -> &Connection { &***g });
storeconn_impl!(&mut Transaction<'_>, |g| -> &Connection { &***g });
storeconn_impl!(&&Transaction<'_>, |g| -> &Connection { &****g });
storeconn_impl!(&&mut Transaction<'_>, |g| -> &Connection { &****g });
storeconn_impl!(&WriteTxn<'_>, |g| -> &Connection { &**g.tx });
storeconn_impl!(&mut WriteTxn<'_>, |g| -> &Connection { &**g.tx });
storeconn_impl!(&&WriteTxn<'_>, |g| -> &Connection { &**g.tx });
storeconn_impl!(&&mut WriteTxn<'_>, |g| -> &Connection { &**g.tx });

/// The restricted write facade handed to a business callback. Wraps the
/// live `Transaction`; exposes only DML/read
/// — never `commit`/`rollback`/tx-boundary, and never a `Connection` or
/// `Transaction` borrow that outlives the closure. `rusqlite`-typed
/// methods preserve the raw error so callers classify a BUSY/constraint
/// at the source; the crate-`Error` variants flatten for prose callers.
pub struct WriteTxn<'t> {
    pub(super) tx: &'t Transaction<'t>,
}

impl<'t> WriteTxn<'t> {
    /// Raw-error `execute` — preserves `rusqlite::Error` (BUSY/constraint
    /// classification survives; the crate `Error` would flatten it).
    pub(crate) fn execute_raw(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> rusqlite::Result<usize> {
        self.tx.execute(sql, params)
    }
    /// `execute` — `pub` so external `tests/` hooks can drive DML on the
    /// restricted facade; the facade itself still forbids tx-boundary/
    /// `commit`/`rollback`/`Connection` escape at `phase=Callback`.
    pub fn execute(&self, sql: &str, params: impl rusqlite::Params) -> Result<usize> {
        self.execute_raw(sql, params).map_err(Into::into)
    }
    /// DML batch on the live tx — `pub` for test hooks; the authorizer
    /// still denies any tx-boundary/DDL the batch tries to sneak in (a
    /// `COMMIT`/`BEGIN` inside `sql` is denied at `phase=Callback`).
    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        self.tx.execute_batch(sql).map_err(Into::into)
    }
    /// `query_row` — `pub` for test hooks that probe the tx.
    pub fn query_row<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<T> {
        self.query_row_raw(sql, params, f).map_err(Into::into)
    }
    /// Raw-error `query_row` — keeps `QueryReturnedNoRows`/BUSY intact.
    pub(crate) fn query_row_raw<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        self.tx.query_row(sql, params, f)
    }
    /// `query_map` returning the collected Vec — `pub` for test hooks;
    /// the `Statement` borrow stays inside the impl so none escapes.
    /// Flattened to the crate `Result` like the other facade verbs.
    pub fn query_map<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        let mut stmt = self.tx.prepare(sql).map_err(Error::from)?;
        let rows = stmt.query_map(params, f).map_err(Error::from)?;
        rows.collect::<rusqlite::Result<Vec<T>>>()
            .map_err(Error::from)
    }
}
