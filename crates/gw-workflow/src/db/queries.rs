use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::KanbanError;
use crate::model::KanbanColumn;

use super::schema::{row_to_card_record, storage_err, CardRecord, SELECT_CARD_COLUMNS};

pub(super) fn normalize_depends_on(raw: &[String]) -> Result<Vec<String>, KanbanError> {
    let mut seen = HashSet::new();
    let mut deduped = Vec::with_capacity(raw.len());
    for dep in raw {
        let trimmed = dep.trim();
        if trimmed.is_empty() {
            return Err(KanbanError::InvalidInput(
                "depends_on entries must not be empty".to_string(),
            ));
        }
        if seen.insert(trimmed.to_string()) {
            deduped.push(trimmed.to_string());
        }
    }
    Ok(deduped)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DfsMark {
    Visiting,
    Visited,
}

fn dfs_cycle_check(
    node: &str,
    graph: &HashMap<String, Vec<String>>,
    marks: &mut HashMap<String, DfsMark>,
) -> Result<(), KanbanError> {
    match marks.get(node).copied() {
        Some(DfsMark::Visiting) => return Err(KanbanError::CycleDetected(node.to_string())),
        Some(DfsMark::Visited) => return Ok(()),
        None => {}
    }
    marks.insert(node.to_string(), DfsMark::Visiting);
    if let Some(neighbors) = graph.get(node) {
        for next in neighbors {
            dfs_cycle_check(next, graph, marks)?;
        }
    }
    marks.insert(node.to_string(), DfsMark::Visited);
    Ok(())
}

pub(super) fn validate_dependencies_and_cycles(
    conn: &Connection,
    card_id: &str,
    depends_on: &[String],
) -> Result<(), KanbanError> {
    for dep in depends_on {
        if dep == card_id {
            return Err(KanbanError::SelfDependency(card_id.to_string()));
        }
    }

    let mut graph: HashMap<String, Vec<String>> = HashMap::new();
    let mut stmt = conn
        .prepare("SELECT id, depends_on_json FROM cards")
        .map_err(|err| storage_err(&err))?;
    let rows = stmt
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let deps_raw: String = row.get(1)?;
            Ok((id, deps_raw))
        })
        .map_err(|err| storage_err(&err))?;

    for item in rows {
        let (id, deps_raw) = item.map_err(|err| storage_err(&err))?;
        let deps: Vec<String> = serde_json::from_str(&deps_raw)
            .map_err(|err| KanbanError::Serialization(err.to_string()))?;
        graph.insert(id, deps);
    }

    for dep in depends_on {
        if !graph.contains_key(dep) {
            return Err(KanbanError::UnknownDependency(dep.clone()));
        }
    }

    graph.insert(card_id.to_string(), depends_on.to_vec());

    let mut marks = HashMap::new();
    dfs_cycle_check(card_id, &graph, &mut marks)
}

pub(super) fn auto_promote_dependents(conn: &Connection, now_ms: i64) -> Result<(), KanbanError> {
    let all_cards = fetch_all_cards(conn)?;
    let states: HashMap<String, KanbanColumn> = all_cards
        .iter()
        .map(|c| (c.id.clone(), c.column_state))
        .collect();

    for card in all_cards {
        if card.column_state == KanbanColumn::BacklogAsk
            && card.ask_blocker.is_none()
            && !card.depends_on.is_empty()
            && are_deps_done(&card.depends_on, &states)
        {
            conn.execute(
                "UPDATE cards SET column_state = 'ready', updated_at_ms = ?2 WHERE id = ?1",
                params![card.id, now_ms],
            )
            .map_err(|err| storage_err(&err))?;
        }
    }
    Ok(())
}

pub(super) fn are_deps_done(depends_on: &[String], states: &HashMap<String, KanbanColumn>) -> bool {
    depends_on
        .iter()
        .all(|dep_id| states.get(dep_id).copied() == Some(KanbanColumn::Done))
}

pub(super) fn load_column_states(
    conn: &Connection,
) -> Result<HashMap<String, KanbanColumn>, KanbanError> {
    let mut stmt = conn
        .prepare("SELECT id, column_state FROM cards")
        .map_err(|err| storage_err(&err))?;
    let rows = stmt
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let col_raw: String = row.get(1)?;
            Ok((id, col_raw))
        })
        .map_err(|err| storage_err(&err))?;

    let mut map = HashMap::new();
    for item in rows {
        let (id, col_raw) = item.map_err(|err| storage_err(&err))?;
        map.insert(id, KanbanColumn::parse(&col_raw)?);
    }
    Ok(map)
}

pub(super) fn fetch_card_opt(
    conn: &Connection,
    card_id: &str,
) -> Result<Option<CardRecord>, KanbanError> {
    let sql = format!("SELECT {SELECT_CARD_COLUMNS} FROM cards WHERE id = ?1");
    conn.query_row(&sql, params![card_id], row_to_card_record)
        .optional()
        .map_err(|err| storage_err(&err))
}

pub(super) fn fetch_card_required(
    conn: &Connection,
    card_id: &str,
) -> Result<CardRecord, KanbanError> {
    fetch_card_opt(conn, card_id)?.ok_or_else(|| KanbanError::NotFound(card_id.to_string()))
}

pub(super) fn fetch_all_cards(conn: &Connection) -> Result<Vec<CardRecord>, KanbanError> {
    let sql = format!(
        "SELECT {SELECT_CARD_COLUMNS} FROM cards ORDER BY updated_at_ms DESC, created_at_ms DESC, id ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|err| storage_err(&err))?;
    let rows = stmt
        .query_map([], row_to_card_record)
        .map_err(|err| storage_err(&err))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|err| storage_err(&err))?);
    }
    Ok(out)
}
