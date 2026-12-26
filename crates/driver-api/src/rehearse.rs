//! Rehearse a write: execute it for real, record every changed row, then roll back.
use crate::*;
use std::collections::HashMap;

pub const MAX_ROWS: usize = 10_000;
const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DmlKind {
    Insert,
    Update,
    Delete,
    Other,
}
/// A validated single write statement. `source` and `filter` are only set for plain
/// one-table statements, which target-only engines need.
#[derive(Clone, Debug)]
pub struct Dml {
    pub sql: String,
    pub kind: DmlKind,
    pub schema: Option<String>,
    pub table: Option<String>,
    pub source: Option<String>,
    pub filter: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RowChange {
    pub before: Option<Row>,
    pub after: Option<Row>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TableDiff {
    pub schema: String,
    pub name: String,
    pub columns: Vec<String>,
    /// Column positions forming the primary key.
    pub key: Vec<usize>,
    /// Columns whose new values differ on every run (sequences, clocks, random IDs).
    pub volatile: Vec<usize>,
    pub rows: Vec<RowChange>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Rehearsal {
    /// Rows the database itself reports for the statement.
    pub reported: u64,
    /// Whether cascades and trigger writes are included.
    pub complete: bool,
    pub warnings: Vec<String>,
    pub tables: Vec<TableDiff>,
}

fn sort_key(row: &Option<Row>) -> String {
    serde_json::to_string(row).unwrap_or_default()
}
impl TableDiff {
    fn masked(&self, volatile: &[usize]) -> Vec<String> {
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .map(|change| {
                let mut after = change.after.clone();
                if let Some(after) = &mut after {
                    for &i in volatile {
                        after[i] = Cell::Null;
                    }
                }
                sort_key(&change.before) + &sort_key(&after)
            })
            .collect();
        rows.sort_unstable();
        rows
    }
    fn find_volatile(&self, other: &Self) -> Vec<usize> {
        let updates = |t: &Self| {
            t.rows
                .iter()
                .filter_map(|r| Some((sort_key(&Some(r.before.clone()?)), r.after.clone()?)))
                .collect::<HashMap<_, _>>()
        };
        let (ours, theirs) = (updates(self), updates(other));
        let inserted = |t: &Self, i: usize| {
            let mut values: Vec<_> = t
                .rows
                .iter()
                .filter(|r| r.before.is_none())
                .filter_map(|r| r.after.as_ref().map(|a| a[i].text()))
                .collect();
            values.sort_unstable();
            values
        };
        (0..self.columns.len())
            .filter(|&i| {
                ours.iter()
                    .any(|(k, a)| theirs.get(k).is_some_and(|b| a[i] != b[i]))
                    || inserted(self, i) != inserted(other, i)
            })
            .collect()
    }
}
impl Rehearsal {
    /// Compare a fresh execution with the approved one. `None` means nothing drifted.
    pub fn drift(&self, fresh: &Self) -> Option<String> {
        if self.reported != fresh.reported {
            return Some(format!(
                "the statement now changes {} rows instead of {}",
                fresh.reported, self.reported
            ));
        }
        for table in &self.tables {
            let name = &table.name;
            let Some(now) = fresh
                .tables
                .iter()
                .find(|t| t.schema == table.schema && t.name == table.name)
            else {
                return Some(format!("{name} is no longer changed"));
            };
            if now.columns != table.columns {
                return Some(format!("the columns of {name} changed"));
            }
            if now.masked(&table.volatile) != table.masked(&table.volatile) {
                return Some(format!("rows in {name} differ from the approved diff"));
            }
        }
        (fresh.tables.len() != self.tables.len()).then(|| "another table is now changed".into())
    }
    /// Learn which values cannot be promised from a second independent run.
    pub fn mark_volatile(&mut self, second: &Self) -> Result<()> {
        for table in &mut self.tables {
            if let Some(other) = second.tables.iter().find(|t| {
                t.schema == table.schema && t.name == table.name && t.columns == table.columns
            }) {
                table.volatile = table.find_volatile(other);
            }
        }
        match self.drift(second) {
            None => Ok(()),
            Some(reason) => Err(Error::new(format!(
                "Two rehearsals disagreed: {reason}. The data is changing or the statement is random. Nothing was changed; try again."
            ))),
        }
    }
    pub fn writes_values(&self) -> bool {
        self.tables
            .iter()
            .any(|t| t.rows.iter().any(|r| r.after.is_some()))
    }
    /// Second-resolution clocks look stable when two runs share the same second.
    pub fn contains_clock(&self) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        self.tables.iter().any(|t| {
            t.rows
                .iter()
                .filter_map(|r| r.after.as_ref())
                .flatten()
                .any(|cell| is_clock(&cell.text(), now))
        })
    }
}
fn is_clock(text: &str, now: i64) -> bool {
    if text
        .parse::<f64>()
        .is_ok_and(|n| (n - now as f64).abs() <= 10.0)
    {
        return true;
    }
    let bytes = text.as_bytes();
    // Minutes and seconds only: this also recognizes local times, whatever their zone.
    bytes.windows(6).any(|w| {
        let digit = |i: usize| i64::from(w[i].wrapping_sub(b'0'));
        if w[0] != b':'
            || w[3] != b':'
            || [1, 2, 4, 5].iter().any(|&i| !(0..=9).contains(&digit(i)))
        {
            return false;
        }
        let value = (digit(1) * 10 + digit(2)) * 60 + digit(4) * 10 + digit(5);
        let distance = (value - now).rem_euclid(1800);
        distance.min(1800 - distance) <= 10
    })
}

/// Bounds memory and approval size while rows are being recorded.
#[derive(Default)]
pub struct Budget {
    rows: usize,
    bytes: usize,
}
impl Budget {
    pub fn add(&mut self, row: &Row) -> Result<()> {
        self.rows += 1;
        self.bytes += row.iter().map(Cell::byte_len).sum::<usize>();
        if self.rows > MAX_ROWS * 2 || self.bytes > MAX_BYTES {
            return Err(Error::new(
                "Too large to rehearse: this write changes more than 10,000 rows or 32 MiB. Narrow it. Nothing was changed.",
            ));
        }
        Ok(())
    }
}

/// Pair removed and added row images by primary key into inserts, updates and deletes.
pub fn pair_rows(key: &[usize], before: Vec<Row>, after: Vec<Row>) -> Vec<RowChange> {
    let id = |row: &Row| -> Vec<String> { key.iter().map(|&i| row[i].text()).collect() };
    let mut after: Vec<Option<Row>> = after.into_iter().map(Some).collect();
    let index: HashMap<_, _> = if key.is_empty() {
        HashMap::new()
    } else {
        after
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.as_ref().map(|r| (id(r), i)))
            .collect()
    };
    let mut changes: Vec<_> = before
        .into_iter()
        .map(|old| RowChange {
            after: index.get(&id(&old)).and_then(|&i| after[i].take()),
            before: Some(old),
        })
        .collect();
    changes.extend(after.into_iter().flatten().map(|row| RowChange {
        before: None,
        after: Some(row),
    }));
    changes.retain(|c| c.before != c.after);
    changes
}

/// Minimal native access needed by engines that can only observe the target table.
#[async_trait]
pub trait TargetSession: Send {
    async fn rows(&mut self, sql: String) -> Result<Vec<Row>>;
    /// Execute the write and return the row count reported by the database.
    async fn write(&mut self, sql: String) -> Result<u64>;
}
pub struct TargetTable<'a> {
    pub table: &'a Table,
    pub columns: &'a [Column],
    /// Native row cap: before the column list or at the end of the SELECT.
    pub top: String,
    pub suffix: String,
    /// Lock hint following the table name.
    pub hint: &'a str,
    pub quote: fn(&str) -> String,
    pub literal: fn(&Cell) -> Result<String>,
}
/// Numbers stay unquoted; text follows the engine's own escaping.
pub fn key_literal(cell: &Cell, text: impl Fn(&str) -> String) -> Result<String> {
    match cell {
        Cell::Number(n) => {
            normalized_number(n)?;
            Ok(n.clone())
        }
        Cell::Text(v) => Ok(text(v)),
        _ => Err(Error::new(
            "Rehearse supports numeric and text primary keys on this engine. Nothing was changed.",
        )),
    }
}
/// Drain a driver's bounded result stream into memory.
pub async fn collect(mut input: mpsc::Receiver<Batch>) -> Result<(Vec<Row>, u64)> {
    let (mut rows, mut affected, mut budget) = (vec![], 0, Budget::default());
    let mut failure = None;
    while let Some(batch) = input.recv().await {
        match batch {
            Batch::Rows(batch) if failure.is_none() => {
                for row in batch {
                    if let Err(error) = budget.add(&row) {
                        failure = Some(error);
                        break;
                    }
                    rows.push(row);
                }
            }
            Batch::Complete { affected: n, .. } => affected = n,
            _ => {}
        }
    }
    failure.map_or(Ok((rows, affected)), Err)
}
pub async fn capture_target(
    session: &mut dyn TargetSession,
    dml: &Dml,
    target: TargetTable<'_>,
) -> Result<Rehearsal> {
    let key: Vec<_> = (0..target.columns.len())
        .filter(|&i| target.columns[i].primary_key)
        .collect();
    if key.is_empty() {
        return Err(Error::new(
            "Rehearse needs a primary key on this table to match rows before and after the write",
        ));
    }
    let source = dml.source.as_deref().ok_or_else(|| {
        Error::new("On this engine, Rehearse supports plain single-table INSERT, UPDATE and DELETE")
    })?;
    let names = target
        .columns
        .iter()
        .map(|c| (target.quote)(&c.name))
        .collect::<Vec<_>>()
        .join(",");
    let everything = format!(
        "{names} FROM {}.{}{}",
        (target.quote)(&target.table.schema),
        (target.quote)(&target.table.name),
        target.hint
    );
    let insert = dml.kind == DmlKind::Insert;
    let select = if insert {
        everything.clone()
    } else {
        let filter = dml
            .filter
            .as_ref()
            .map_or(String::new(), |f| format!(" WHERE {f}"));
        format!("{names} FROM {source}{}{filter}", target.hint)
    };
    let before = session
        .rows(format!("SELECT {}{select}{}", target.top, target.suffix))
        .await?;
    if before.len() > MAX_ROWS {
        return Err(Error::new(if insert {
            "On this engine, Rehearse supports INSERT into tables of up to 10,000 rows. Nothing was changed."
        } else {
            "Too large to rehearse: this write matches more than 10,000 rows. Narrow it. Nothing was changed."
        }));
    }
    let reported = session.write(dml.sql.clone()).await?;
    if insert && reported > MAX_ROWS as u64 {
        return Err(Error::new(
            "Too large to rehearse: this INSERT adds more than 10,000 rows. Nothing was changed.",
        ));
    }
    let mut after = vec![];
    if insert {
        after = session.rows(format!("SELECT {everything}")).await?;
    } else {
        for rows in before.chunks(200) {
            let filter = rows
                .iter()
                .map(|row| {
                    let predicates = key
                        .iter()
                        .map(|&i| {
                            Ok(format!(
                                "{}={}",
                                (target.quote)(&target.columns[i].name),
                                (target.literal)(&row[i])?
                            ))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    Ok(format!("({})", predicates.join(" AND ")))
                })
                .collect::<Result<Vec<_>>>()?
                .join(" OR ");
            after.extend(
                session
                    .rows(format!("SELECT {everything} WHERE {filter}"))
                    .await?,
            );
        }
    }
    let matched = before.len();
    let rows = pair_rows(&key, before, after);
    let removed = rows.iter().filter(|r| r.after.is_none()).count();
    if dml.kind == DmlKind::Update && removed > 0 {
        return Err(Error::new(
            "This UPDATE changes primary keys, which Rehearse cannot follow on this engine. Nothing was changed.",
        ));
    }
    if dml.kind == DmlKind::Delete && removed != matched || !insert && reported > matched as u64 {
        return Err(Error::new(
            "The database changed other rows than the captured ones. Nothing was changed.",
        ));
    }
    Ok(Rehearsal {
        reported,
        complete: false,
        warnings: vec![
            "Partial view: only the target table is compared. Cascades and trigger writes in other tables are not shown.".into(),
        ],
        tables: if rows.is_empty() {
            vec![]
        } else {
            vec![TableDiff {
                schema: target.table.schema.clone(),
                name: target.table.name.clone(),
                columns: target.columns.iter().map(|c| c.name.clone()).collect(),
                key,
                volatile: vec![],
                rows,
            }]
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn n(v: &str) -> Cell {
        Cell::Number(v.into())
    }
    fn diff(rows: Vec<RowChange>) -> Rehearsal {
        Rehearsal {
            reported: rows.len() as u64,
            complete: true,
            warnings: vec![],
            tables: vec![TableDiff {
                schema: "main".into(),
                name: "t".into(),
                columns: vec!["id".into(), "v".into()],
                key: vec![0],
                volatile: vec![],
                rows,
            }],
        }
    }
    fn insert(id: &str, v: &str) -> RowChange {
        RowChange {
            before: None,
            after: Some(vec![n(id), n(v)]),
        }
    }
    #[test]
    fn volatile_ids_do_not_drift_but_real_values_do() {
        let mut first = diff(vec![insert("9", "1"), insert("10", "2")]);
        first
            .mark_volatile(&diff(vec![insert("11", "1"), insert("12", "2")]))
            .unwrap();
        assert_eq!(first.tables[0].volatile, [0]);
        assert_eq!(
            first.drift(&diff(vec![insert("13", "2"), insert("14", "1")])),
            None
        );
        assert!(
            first
                .drift(&diff(vec![insert("13", "2"), insert("14", "3")]))
                .is_some()
        );
        assert!(first.drift(&diff(vec![insert("13", "2")])).is_some());
    }
    #[test]
    fn changed_before_images_always_drift() {
        let delete = |v: &str| {
            diff(vec![RowChange {
                before: Some(vec![n("1"), n(v)]),
                after: None,
            }])
        };
        assert!(delete("1").drift(&delete("1")).is_none());
        assert!(delete("1").drift(&delete("2")).is_some());
        assert!(delete("1").clone().mark_volatile(&delete("2")).is_err());
    }
    #[test]
    fn rows_pair_by_key_and_ignore_no_ops() {
        let row = |id, v| vec![n(id), n(v)];
        let changes = pair_rows(
            &[0],
            vec![row("1", "a"), row("2", "b"), row("3", "c")],
            vec![row("2", "z"), row("3", "c"), row("4", "d")],
        );
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].after, None);
        assert_eq!(changes[1].after, Some(row("2", "z")));
        assert_eq!(changes[2].before, None);
    }
    #[test]
    fn recognizes_clock_values_only() {
        assert!(is_clock("2026-01-01 14:20:03", 20 * 60));
        assert!(is_clock("1700000003", 1_700_000_000));
        assert!(!is_clock("2026-01-01 14:05:03", 20 * 60));
        assert!(!is_clock("12.5", 1_700_000_000));
    }
}
