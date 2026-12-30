//! Retrieval: ranked search and reading whole memories.
//!
//! Search considers every memory the selection covers (by default the active
//! global memories and the requested projects'). Keyword relevance stems
//! the topic's words, weighs each by how rare it is among the candidates and
//! by the field that holds it (category, title, type, then the text), adds
//! the topic's literal anchors a memory holds, and scores a memory by its
//! best passage, read from the keyword index when it is current and from
//! every candidate's own text otherwise, with the same result; the hit of a
//! memory with more than one passage carries that passage. With an
//! embedding endpoint configured it is fused with semantic similarity by reciprocal rank. A
//! project memory's fused score counts [`PROJECT_BONUS`] more, so it wins an
//! equal match but not a clearly stronger one; without a topic, project
//! memories come first. Equal keyword scores are ordered by whether their
//! negations agree with the topic's ([`negation`]), then by recency; equal
//! fused scores by the keyword order, which sees negation where similarity
//! does not, then by recency.

mod negation;

pub(super) use super::ids::SHORT_ID;
use super::{
    Memory, history,
    ids::resolve,
    index::{
        self, CONTEXT_SLOT, Candidates, Hit, embed, passages,
        stems::{Stems, Text},
        weights::{ANCHOR_WEIGHT, rarity, weight},
    },
    page::{Paging, page},
    schema::{connect, get},
    selection::{Filter, Selection, candidates},
};
use anyhow::{Result, bail};
use clap::Args;
use rusqlite::{Connection, OptionalExtension};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, PoisonError},
};
use uuid::Uuid;

/// Smoothing constant of reciprocal rank fusion. The customary 60 suits lists
/// of thousands; a store's matches number tens, and 60 flattens their fused
/// scores until order barely depends on rank. On the retrieval benchmark
/// (evals/retrieval, qwen3-embedding:4b) fused MRR falls smoothly with it:
/// 0.80 at 5, 0.76 at 10, 0.71 at 20, and on a real store of 55 memories
/// 0.80, 0.78, 0.75. Below 5, project memories start losing equal matches.
const FUSION: f64 = 5.0;

/// How much more a project memory's fused score counts than a global one's:
/// enough that a project lesson beats a global rule matching as well, not
/// one matching clearly better. With [`FUSION`] at 5 it is worth about one
/// rank place in both rankings. On the retrieval benchmark 0.3 keeps every
/// project lesson that ties a global rule first, with qwen3-embedding,
/// nomic-embed-text and embeddinggemma alike; 0.2 loses one of the ten on
/// two of them, and 0.4 lowers fused MRR by 0.02 to 0.03.
const PROJECT_BONUS: f64 = 0.3;

/// How far down the keyword order ties are ordered by their negations
/// ([`negation`]): the first two pages of a search. Each tied memory in
/// reach is read in full, so a one-word topic tying thousands of memories
/// on a large store reads at most this many; ties further down keep
/// recency, and every page of a search sees the same order.
const NEGATION_TIES: usize = 2 * SEARCH_PAGE;

/// Memories a topic may match by meaning alone, on top of every keyword
/// match: beyond the closest few, similarity rarely means relevance.
const SEMANTIC_MATCHES: usize = 20;

/// How far below the best match, as a share of the gap between the best and
/// the median similarity of the topic's candidates, a memory still matches
/// by meaning. Relative, because models spread cosines differently: on the
/// retrieval benchmark the best-to-median gap is 0.29 with qwen3-embedding,
/// 0.18 with nomic-embed-text and 0.30 with embeddinggemma, so a fixed
/// cosine margin trimmed nothing for one model and most for another. At
/// 0.75 no target is lost with any of them (their largest relative gaps are
/// 1.03, matched by keyword, 0.83 and 0.66) and a topic lists about 10 to 12
/// memories, not 20; at 0.5 targets start to drop.
const SEMANTIC_SPREAD: f32 = 0.75;

#[derive(Args, Deserialize, Serialize, JsonSchema)]
pub struct Search {
    /// What to look for; without it every memory in scope matches, newest first.
    #[arg(default_value = "")]
    // `query` is the name agents reach for; unknown names are ignored, so
    // without it a search for a topic returned the whole store.
    #[serde(default, alias = "query")]
    pub topic: String,
    #[command(flatten)]
    #[serde(flatten)]
    pub selection: Selection,
    #[command(flatten)]
    #[serde(flatten)]
    pub paging: Paging,
}

#[derive(Args, Deserialize, Serialize, JsonSchema)]
pub struct Read {
    /// Up to 20 memory ids, each in full or as the first 8 characters the index shows. Give ids or a category, not both; with ids, status applies and projects and scope are ignored. Ids that match nothing are listed under unknown.
    #[serde(default)]
    pub ids: Vec<String>,
    /// With a category: which memories of it, as for index and search.
    #[command(flatten)]
    #[serde(flatten)]
    pub selection: Selection,
    /// Pages a category read; ids are at most 20 and need no paging.
    #[command(flatten)]
    #[serde(flatten)]
    pub paging: Paging,
    /// Also return each memory's history, oldest first: each change's operation, time, client and replaced values; restore an earlier wording with update. A forgotten memory's id returns what is left under forgotten.
    #[arg(long)]
    #[serde(default)]
    pub history: bool,
}

/// Most ids one read accepts; more is a listing, which category or index gives.
const READ_IDS: usize = 20;

/// The arrays keyword scoring fills, kept for the next search with the rest
/// of [`Buffers`].
#[derive(Default)]
struct Scoring {
    /// For each candidate, a row of the weight of the strongest field
    /// holding each query term anywhere in the memory, which its rarity
    /// counts.
    weights: Vec<f64>,
    /// The same in slot 0 alone, which counts for every passage.
    whole: Vec<f64>,
    /// For each candidate, a row of whether any of its rows holds each
    /// query anchor, and whether slot 0 does.
    anchored: Vec<bool>,
    anchored_whole: Vec<bool>,
    rarity: Vec<f64>,
    anchor_rarity: Vec<f64>,
    scores: Vec<f64>,
    /// Each candidate's best passage slot; 0 where no passage adds to what
    /// slot 0 holds.
    best: Vec<i64>,
    /// What each candidate's best passage adds.
    gains: Vec<f64>,
}

/// Each memory's keyword relevance, into `s.scores`, and its best passage,
/// into `s.best`, from `found`: the hits on `terms` query stems and
/// `anchors` query anchors of the rows of `count` memories. Every stem
/// counts its field's weight times its rarity among the memories, BM25's
/// inverse document frequency, so a word most memories share adds little
/// and one that few hold adds much; an anchor held as written adds
/// [`ANCHOR_WEIGHT`] times its own rarity. A memory scores what its slot 0
/// holds plus the best of its passages, so a long memory matching in many
/// passages does not outrank a short one matching as well in one.
fn keyword_scores(
    found: &mut [(usize, i64, Hit)],
    terms: usize,
    anchors: usize,
    count: usize,
    s: &mut Scoring,
) {
    let Scoring {
        weights,
        whole,
        anchored,
        anchored_whole,
        rarity: term_rarity,
        anchor_rarity,
        scores,
        best,
        gains,
    } = s;
    for row in [&mut *weights, &mut *whole] {
        row.clear();
        row.resize(count * terms, 0.0);
    }
    for row in [&mut *anchored, &mut *anchored_whole] {
        row.clear();
        row.resize(count * anchors, false);
    }
    for &(i, slot, hit) in found.iter() {
        match hit {
            Hit::Term(t, field) => {
                let at = i * terms + t;
                weights[at] = weights[at].max(weight(field));
                if slot == 0 {
                    whole[at] = whole[at].max(weight(field));
                }
            }
            Hit::Anchor(a) => {
                anchored[i * anchors + a] = true;
                anchored_whole[i * anchors + a] |= slot == 0;
            }
        }
    }
    let all = count as f64;
    term_rarity.clear();
    term_rarity.extend((0..terms).map(|t| {
        rarity(
            all,
            (0..count).filter(|&i| weights[i * terms + t] > 0.0).count() as f64,
        )
    }));
    anchor_rarity.clear();
    anchor_rarity.extend((0..anchors).map(|a| {
        rarity(
            all,
            (0..count).filter(|&i| anchored[i * anchors + a]).count() as f64,
        )
    }));
    scores.clear();
    scores.extend((0..count).map(|i| {
        let stems: f64 = whole[i * terms..(i + 1) * terms]
            .iter()
            .zip(term_rarity.iter())
            .map(|(weight, idf)| weight * idf)
            .sum();
        let literal: f64 = anchored_whole[i * anchors..(i + 1) * anchors]
            .iter()
            .zip(anchor_rarity.iter())
            .filter(|(held, _)| **held)
            .map(|(_, idf)| ANCHOR_WEIGHT * idf)
            .sum();
        stems + literal
    }));
    best.clear();
    best.resize(count, 0);
    // A passage's gain is what its own stems and anchors add to slot 0's;
    // grouped by memory and slot, the best gain of each memory counts.
    // Sorted whole, so each gain sums in one order whichever path found the
    // hits, and equal scores stay equal.
    found.sort_unstable();
    gains.clear();
    gains.resize(count, 0.0);
    for group in found.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        let (i, slot, _) = group[0];
        if slot == 0 {
            continue;
        }
        let gain: f64 = group
            .iter()
            .map(|&(_, _, hit)| match hit {
                Hit::Term(t, field) => {
                    (weight(field) - whole[i * terms + t]).max(0.0) * term_rarity[t]
                }
                Hit::Anchor(a) if !anchored_whole[i * anchors + a] => {
                    ANCHOR_WEIGHT * anchor_rarity[a]
                }
                Hit::Anchor(_) => 0.0,
            })
            .sum();
        if gain > gains[i] {
            gains[i] = gain;
            best[i] = slot;
        }
    }
    for (score, gain) in scores.iter_mut().zip(gains.iter()) {
        *score += *gain;
    }
}

fn recency(m: &Memory) -> (&str, i64) {
    (&m.updated_at, m.sequence)
}

fn add_ranking(order: &[usize], fused: &mut [f64]) {
    for (rank, &i) in order.iter().enumerate() {
        fused[i] += 1.0 / (FUSION + rank as f64 + 1.0);
    }
}

/// What a topic matched, best first, and whether meaning ranked it beside
/// the keywords.
pub(super) struct Ranked {
    pub(super) ids: Vec<Uuid>,
    /// The slot of each one's best passage (see `index::rows`); 0 where no
    /// passage matched more than the whole memory did.
    pub(super) passages: Vec<i64>,
    /// An embeddings endpoint is configured and answered for this topic;
    /// false without a topic, without an endpoint, or when it failed.
    pub(super) semantic: bool,
}

/// Memories matching `topic`, best first. Without a topic every candidate
/// matches. Semantic similarity, when available, adds the `limit` most similar
/// memories to the keyword matches and fuses both rankings.
pub(super) fn rank(
    conn: &Connection,
    filter: &Filter,
    topic: &str,
    limit: usize,
) -> Result<Ranked> {
    rank_with(conn, filter, topic, limit, BUFFERS.take().buffers())
}

/// [`rank`] in `buffers`, which it leaves holding this search's arrays.
fn rank_with(
    conn: &Connection,
    filter: &Filter,
    topic: &str,
    limit: usize,
    buffers: &mut Buffers,
) -> Result<Ranked> {
    let mut stems = Stems::new();
    // Both sorted, as hits look them up.
    let query: Vec<String> = stems.all(topic).into_iter().collect();
    let anchors: Vec<String> = if query.is_empty() {
        Vec::new()
    } else {
        passages::query_anchors(topic).into_iter().collect()
    };
    let semantic = if query.is_empty() {
        None
    } else {
        embed::Config::from_env()
    };
    let indexed = index::ready(conn)?;
    let Buffers {
        candidates: covered,
        found,
        scoring,
        matched,
        fused,
        by_keyword,
        keyword_place,
        by_meaning,
        order,
        similar,
        values,
    } = buffers;
    let terms = query.len();
    found.clear();
    if indexed {
        index::covered(conn, filter, covered)?;
        if terms > 0 {
            index::hits(conn, covered, &query, &anchors, |i, slot, hit| {
                found.push((i, slot, hit));
            })?;
        }
    } else {
        // Without a current keyword index, search splits and stems every
        // candidate itself, so it reads every candidate in full.
        covered.clear();
        for m in candidates(conn, filter)? {
            let i = covered.len();
            covered.push(m.id, m.scope == "project", &m.updated_at, m.sequence);
            if terms > 0 {
                let rows = index::rows(&mut stems, Text::from(&m));
                index::row_hits(&rows, i, &query, &anchors, |i, slot, hit| {
                    found.push((i, slot, hit));
                });
            }
        }
    }
    let count = covered.len();
    keyword_scores(found, terms, anchors.len(), count, scoring);
    let scores = &scoring.scores;
    matched.clear();
    matched.extend(scores.iter().map(|&s| query.is_empty() || s > 0.0));
    fused.clear();
    fused.resize(count, 0.0);
    let mut semantic_ranked = false;
    // Every order compared ends with a memory's key or rowid, which no two
    // share, so an unstable sort gives the one order a stable sort would.
    by_keyword.clear();
    by_keyword.extend((0..count).filter(|&i| scores[i] > 0.0));
    by_keyword.sort_unstable_by(|&a, &b| {
        scores[b]
            .total_cmp(&scores[a])
            .then_with(|| covered.recency(b).cmp(&covered.recency(a)))
    });
    order_negations(
        conn,
        topic,
        &query,
        scores,
        &covered.ids,
        by_keyword,
        &mut stems,
    )?;
    keyword_place.clear();
    keyword_place.resize(count, usize::MAX);
    for (place, &i) in by_keyword.iter().enumerate() {
        keyword_place[i] = place;
    }
    add_ranking(by_keyword, fused);
    if let Some(config) = &semantic {
        match index::similarities(conn, config, topic, covered, similar) {
            Ok(()) => {
                by_meaning.clear();
                by_meaning.extend((0..count).filter(|&i| similar[i].is_some()));
                let value = |i: usize| similar[i].unwrap_or(f32::NEG_INFINITY);
                by_meaning.sort_unstable_by(|&a, &b| {
                    value(b)
                        .total_cmp(&value(a))
                        .then_with(|| covered.recency(b).cmp(&covered.recency(a)))
                });
                let floor = similarity_floor(similar, values);
                for &i in by_meaning.iter().take(limit) {
                    if value(i) >= floor {
                        matched[i] = true;
                    }
                }
                add_ranking(by_meaning, fused);
                semantic_ranked = true;
            }
            Err(err) => embed::warn(format!("{err:#}")),
        }
    }
    let local = |i: usize| covered.local[i];
    let score = |i: usize| {
        if local(i) {
            fused[i] * (1.0 + PROJECT_BONUS)
        } else {
            fused[i]
        }
    };
    order.clear();
    order.extend((0..count).filter(|&i| matched[i]));
    // Without a topic every score is 0, so project memories come first.
    order.sort_unstable_by(|&a, &b| {
        score(b)
            .total_cmp(&score(a))
            .then_with(|| local(b).cmp(&local(a)))
            .then_with(|| keyword_place[a].cmp(&keyword_place[b]))
            .then_with(|| covered.recency(b).cmp(&covered.recency(a)))
    });
    Ok(Ranked {
        ids: order.iter().map(|&i| covered.ids[i]).collect(),
        passages: order.iter().map(|&i| scoring.best[i]).collect(),
        semantic: semantic_ranked,
    })
}

/// Reorders each run of equal scores within the first [`NEGATION_TIES`]
/// places of `by_keyword`, recency-ordered, so a memory whose negations
/// disagree with the topic's comes after one whose agree; the sort is
/// stable, so recency still orders equal disagreements.
fn order_negations(
    conn: &Connection,
    topic: &str,
    query: &[String],
    scores: &[f64],
    ids: &[Uuid],
    by_keyword: &mut [usize],
    stems: &mut Stems,
) -> Result<()> {
    let reach = by_keyword.len().min(NEGATION_TIES);
    let mut stance = None;
    let mut start = 0;
    while start < reach {
        let score = scores[by_keyword[start]];
        let end = start
            + by_keyword[start..reach]
                .iter()
                .take_while(|&&i| scores[i].total_cmp(&score).is_eq())
                .count();
        if end - start > 1 {
            let topic = stance.get_or_insert_with(|| negation::Stance::of([topic], stems));
            let mut tied = Vec::with_capacity(end - start);
            for &i in &by_keyword[start..end] {
                let off = get(conn, ids[i])?
                    .map_or(0, |m| negation::disagreements(&m, topic, query, stems));
                tied.push((off, i));
            }
            tied.sort_by_key(|&(off, _)| off);
            for (place, (_, i)) in by_keyword[start..end].iter_mut().zip(tied) {
                *place = i;
            }
        }
        start = end;
    }
    Ok(())
}

/// The arrays one search ranks with, kept for the next: see
/// [`Candidates`] for why a search does not allocate its own.
#[derive(Default)]
struct Buffers {
    candidates: Candidates,
    /// Each hit of the topic: the candidate, the row's slot, and what it
    /// holds.
    found: Vec<(usize, i64, Hit)>,
    scoring: Scoring,
    matched: Vec<bool>,
    fused: Vec<f64>,
    by_keyword: Vec<usize>,
    /// Each candidate's place in `by_keyword`, `usize::MAX` for one the
    /// topic's words do not match.
    keyword_place: Vec<usize>,
    by_meaning: Vec<usize>,
    order: Vec<usize>,
    similar: Vec<Option<f32>>,
    values: Vec<f32>,
}

/// Buffers no search is using: a server that runs searches at once takes
/// one set each, so there are as many as searches ever ran together.
struct Pool(Mutex<Vec<Buffers>>);

static BUFFERS: Pool = Pool(Mutex::new(Vec::new()));

impl Pool {
    fn take(&self) -> Borrowed<'_> {
        let mut free = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Borrowed {
            pool: self,
            buffers: Some(free.pop().unwrap_or_default()),
        }
    }
}

/// A search's set of [`Buffers`], handed back to its pool when it drops.
struct Borrowed<'p> {
    pool: &'p Pool,
    buffers: Option<Buffers>,
}

impl Borrowed<'_> {
    fn buffers(&mut self) -> &mut Buffers {
        self.buffers
            .as_mut()
            .expect("a search holds its buffers until it drops them")
    }
}

impl Drop for Borrowed<'_> {
    fn drop(&mut self) {
        if let Some(buffers) = self.buffers.take() {
            self.pool
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(buffers);
        }
    }
}

/// `memories` as read and search return them: each without its empty
/// fields (an empty text or list, or a null), which a field left out says
/// as well and which cost an agent's context about a third of each memory.
/// Exports keep every field. An empty `guard` stays: it says that no step
/// can show the rule broken, and none at all that nobody has said.
fn compact(memories: &[Memory]) -> Result<Value> {
    let mut memories = serde_json::to_value(memories)?;
    for memory in memories.as_array_mut().into_iter().flatten() {
        if let Some(fields) = memory.as_object_mut() {
            fields.retain(|name, value| match value {
                Value::Null => false,
                Value::String(text) => !text.is_empty(),
                Value::Array(items) => !items.is_empty() || name == "guard",
                _ => true,
            });
        }
        super::note_tentative(memory);
    }
    Ok(memories)
}

/// Fewest candidates whose similarities say how far apart a topic's
/// matches lie: with one or two, the median is a match itself.
const SPREAD_SAMPLE: usize = 3;

/// The lowest similarity that still matches by meaning: [`SEMANTIC_SPREAD`]
/// of the way from the best similarity down to the median one. Below
/// [`SPREAD_SAMPLE`] candidates every one may match.
fn similarity_floor(similar: &[Option<f32>], values: &mut Vec<f32>) -> f32 {
    values.clear();
    values.extend(similar.iter().flatten());
    if values.len() < SPREAD_SAMPLE {
        return f32::NEG_INFINITY;
    }
    // The element a full sort would put in the middle, without sorting.
    let middle = values.len() / 2;
    let (_, &mut median, _) = values.select_nth_unstable_by(middle, f32::total_cmp);
    let best = values
        .iter()
        .copied()
        .max_by(f32::total_cmp)
        .expect("at least SPREAD_SAMPLE values");
    best - SEMANTIC_SPREAD * (best - median)
}

/// `found` as one page of a result: `memories`, and `next_cursor` when more remain.
fn paged(found: Vec<Memory>, paging: &Paging) -> Result<Value> {
    let ids: Vec<Uuid> = found.iter().map(|m| m.id).collect();
    let (memories, next) = page(found, &ids, paging)?;
    let mut result = json!({ "memories": compact(&memories)? });
    if let Some(next) = next {
        result["next_cursor"] = json!(next);
    }
    Ok(result)
}

/// A search's page unless asked otherwise: agents asked for 5 to 20 of the
/// best matches, and each full memory costs their context about a
/// kilobyte. Index and category reads, which list, keep the larger page.
const SEARCH_PAGE: usize = 20;

/// Memories matching `input`, best first, one page at a time.
pub fn search(db: &Path, input: &Search) -> Result<Value> {
    let conn = connect(db)?;
    let filter = input.selection.filter()?;
    let paging = Paging {
        cursor: input.paging.cursor.clone(),
        page_size: Some(input.paging.page_size.unwrap_or(SEARCH_PAGE)),
    };
    let ranked = rank(&conn, &filter, &input.topic, SEMANTIC_MATCHES)?;
    let (shown, next) = page(ranked.ids.clone(), &ranked.ids, &paging)?;
    let best: HashMap<Uuid, i64> = ranked
        .ids
        .iter()
        .copied()
        .zip(ranked.passages.iter().copied())
        .collect();
    // Only the page is read in full. A memory forgotten since it was ranked
    // is left out of the page.
    // A search leaves out the guards: their examples would lengthen every
    // hit, and `read` gives them with the memory that is needed.
    let mut memories = Vec::with_capacity(shown.len());
    for id in shown {
        memories.extend(get(&conn, id)?.map(|memory| Memory {
            guard: None,
            ..memory
        }));
    }
    let mut shown = compact(&memories)?;
    for (hit, m) in shown.as_array_mut().into_iter().flatten().zip(&memories) {
        let (text, count) = passage(m, best.get(&m.id).copied().unwrap_or(0));
        // A memory of one passage is that passage: its content says it once.
        if count > 1 {
            hit["passage"] = json!(text);
        }
        hit["passages"] = json!(count);
    }
    let mut result = json!({ "memories": shown });
    add_ended(&conn, &mut result)?;
    if let Some(next) = next {
        result["next_cursor"] = json!(next);
    }
    // Lets an agent tell "nothing found" from "semantic search is off".
    result["semantic"] = json!(ranked.semantic);
    Ok(result)
}

/// The passage of `m` in `slot` (see `index::rows`), cut from its text, and
/// how many passages it has. A memory none of whose passages matched more
/// than the whole memory shows its first.
pub(super) fn passage(m: &Memory, slot: i64) -> (&str, usize) {
    let parts = passages::split(&m.content);
    let count = parts.len() + usize::from(!m.context.is_empty());
    let text = if slot == CONTEXT_SLOT && !m.context.is_empty() {
        m.context.as_str()
    } else {
        usize::try_from(slot)
            .ok()
            .and_then(|slot| slot.checked_sub(1))
            .and_then(|n| parts.get(n))
            .or(parts.first())
            .map_or("", |place| &m.content[place.clone()])
    };
    (text.trim(), count)
}

/// The order memories take inside an index group or a category read: project
/// memories first, then those confirmed in more conversations, then newest.
pub(super) fn group_order(a: &Memory, b: &Memory) -> std::cmp::Ordering {
    (a.scope != "project")
        .cmp(&(b.scope != "project"))
        .then_with(|| b.confirmations.cmp(&a.confirmations))
        .then_with(|| recency(b).cmp(&recency(a)))
}

/// Full memories by id or by category, in the shape search returns. Ids
/// that match nothing are listed under `unknown`, and memories whose status
/// the status filter leaves out (inactive ones, by default) under
/// `excluded`, so none is skipped silently.
pub fn read(db: &Path, input: &Read) -> Result<Value> {
    let conn = connect(db)?;
    let selection = &input.selection;
    let category = selection
        .category
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty());
    match (input.ids.is_empty(), category) {
        (false, None) => {}
        (true, Some(_)) => {
            let mut found = candidates(&conn, &selection.filter()?)?;
            found.sort_by(group_order);
            let mut result = paged(found, &input.paging)?;
            add_observations(&conn, &mut result)?;
            add_ended(&conn, &mut result)?;
            if input.history {
                add_history(&conn, &mut result)?;
            }
            return Ok(result);
        }
        _ => bail!(
            "Give either ids or a category; to list memories by project or scope, use index with those filters"
        ),
    }
    // An id names one memory in any scope, so the projects and scope an
    // agent carries over from index change nothing and are let through;
    // type, source and origin would look like they filter, and do not.
    let ignored = Selection {
        status: selection.status,
        projects: selection.projects.clone(),
        scope: selection.scope,
        ..Selection::default()
    };
    if selection.narrows_beyond(&ignored) {
        bail!(
            "Ids are read as they are; only status applies to them, the other filters to a category read"
        );
    }
    if input.paging.cursor.is_some() || input.paging.page_size.is_some() {
        bail!("cursor and page_size page a category read; ids need no paging");
    }
    if input.ids.len() > READ_IDS {
        bail!("Read at most {READ_IDS} ids at a time; read a category for more");
    }
    let (mut memories, mut unknown, mut excluded) = (Vec::new(), Vec::new(), Vec::new());
    for wanted in &input.ids {
        match resolve(&conn, wanted)? {
            None => unknown.push(wanted.trim().to_owned()),
            Some(id) => {
                let Some(memory) = get(&conn, id)? else {
                    unknown.push(wanted.trim().to_owned());
                    continue;
                };
                let ended: bool = conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM out_of_force WHERE id=?1)",
                    [memory.id.to_string()],
                    |r| r.get(0),
                )?;
                if selection.status.covers(&memory.status, ended) {
                    memories.push(memory);
                } else {
                    excluded.push(json!({"id": memory.id, "status": memory.status}));
                }
            }
        }
    }
    let mut result = json!({ "memories": compact(&memories)? });
    add_observations(&conn, &mut result)?;
    add_ended(&conn, &mut result)?;
    if input.history {
        add_history(&conn, &mut result)?;
        // A forgotten memory's tombstones say when it went, and by whom.
        let mut forgotten = Vec::new();
        unknown.retain(|wanted| match history::forgotten(&conn, wanted) {
            Ok(Some(id)) => {
                forgotten.push(id);
                false
            }
            _ => true,
        });
        if !forgotten.is_empty() {
            result["forgotten"] = forgotten
                .into_iter()
                .map(|id| Ok(json!({"id": id, "history": history::events(&conn, id)?})))
                .collect::<Result<Value>>()?;
        }
    }
    if !unknown.is_empty() {
        result["unknown"] = json!(unknown);
    }
    if !excluded.is_empty() {
        result["excluded"] = json!(excluded);
    }
    Ok(result)
}

/// Observations of one memory a read shows, newest first; the rest are
/// counted, and `history` lists them all. Two keep a read of a note seen
/// in many conversations within what the memory's own content may hold
/// (each evidence is at most 2,000 characters, the content 4,000), while
/// still showing whether the latest sighting agrees with the one before.
const OBSERVATIONS_READ: usize = 2;

/// Adds to each observed memory of `result` the newest observations its
/// history holds, as `observations`, and how many more as
/// `observations_more`. Only an observed memory gains observations; one
/// the user made their own keeps its sightings in the history, which
/// `history` shows, so no other memory costs a query.
fn add_observations(conn: &Connection, result: &mut Value) -> Result<()> {
    for memory in result["memories"].as_array_mut().into_iter().flatten() {
        if memory["source"].as_str() != Some(super::Source::Observed.name()) {
            continue;
        }
        let Some(id) = memory["id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            continue;
        };
        let mut observations = history::observations(conn, id)?;
        if observations.is_empty() {
            continue;
        }
        let more = observations.len().saturating_sub(OBSERVATIONS_READ);
        observations.truncate(OBSERVATIONS_READ);
        memory["observations"] = json!(observations);
        if more > 0 {
            memory["observations_more"] = json!(more);
        }
    }
    Ok(())
}

/// Marks each memory of `result` whose condition ended with `ended`: its
/// end record (when, how, the evidence and the conversation), or for a
/// date that has passed, that date with how `date`. Only a read that asks
/// for memories out of force, or names them by id, shows any.
fn add_ended(conn: &Connection, result: &mut Value) -> Result<()> {
    let mut statement =
        conn.prepare("SELECT ended_at,how,evidence,origin FROM memory_ended WHERE memory_id=?1")?;
    let now: String = conn.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ','now')", [], |r| {
        r.get(0)
    })?;
    for memory in result["memories"].as_array_mut().into_iter().flatten() {
        let Some(id) = memory["id"].as_str().map(str::to_owned) else {
            continue;
        };
        let end = statement
            .query_row([&id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .optional()?;
        if let Some((at, how, evidence, origin)) = end {
            let mut ended = json!({"at": at, "how": how, "evidence": evidence});
            if !origin.is_empty() {
                ended["origin"] = json!(origin);
            }
            memory["ended"] = ended;
        } else if let Some(date) = memory["until"]["date"].as_str()
            && date <= now.as_str()
        {
            memory["ended"] = json!({"at": date, "how": "date"});
        }
    }
    Ok(())
}

/// Adds each memory's events to the memories of `result`, as `history`.
fn add_history(conn: &Connection, result: &mut Value) -> Result<()> {
    for memory in result["memories"].as_array_mut().into_iter().flatten() {
        let Some(id) = memory["id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            continue;
        };
        memory["history"] = json!(history::events(conn, id)?);
    }
    Ok(())
}

/// Types whose explicit, confirmed memories are standing rules: the index
/// lists them under Rules.
pub(super) const RULE_TYPES: [&str; 3] = ["preference", "constraint", "value"];

pub(super) fn standing_rule(m: &Memory) -> bool {
    is_rule(&m.source, &m.status, &m.memory_type)
}

/// Whether a memory with these fields is a standing rule: what reaches the
/// index's Rules section, the instruction files and an import's preview.
pub(super) fn is_rule(source: &str, status: &str, memory_type: &str) -> bool {
    source == "explicit" && status == "confirmed" && RULE_TYPES.contains(&memory_type)
}

/// An SQL condition over a row of `memories` that holds for a standing
/// rule, as [`is_rule`] decides.
pub(super) fn rule_condition() -> String {
    let types = RULE_TYPES
        .iter()
        .map(|t| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(",");
    format!("(source='explicit' AND status='confirmed' AND memory_type IN ({types}))")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A seeded xorshift generator.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    fn negations_order_ties_only_within_the_first_two_pages() {
        let dir = tempfile::tempdir().unwrap();
        let conn = connect(&dir.path().join("memories.sqlite3")).unwrap();
        let insert = |title: &str| {
            let id = Uuid::new_v4();
            conn.execute(
                "INSERT INTO memories (id,memory_type,category,title,content) VALUES (?1,'fact','tools',?2,?2)",
                rusqlite::params![id.to_string(), title],
            )
            .unwrap();
            id
        };
        // Every memory matches "release" in its title alike. The oldest and
        // the newest negate it; recency alone puts the newest first and the
        // oldest last.
        let oldest = insert("Not release the build");
        // The documented reach: two pages of a search.
        let reach = 2 * SEARCH_PAGE;
        for _ in 0..reach {
            insert("Release the build");
        }
        let newest = insert("Not release the build");
        let filter = Selection::default().filter().unwrap();
        let ranked = rank(&conn, &filter, "release", 20).unwrap();
        let place = |id| ranked.ids.iter().position(|&i| i == id).unwrap();
        assert_eq!(ranked.ids.len(), reach + 2);
        // Within reach, the negation moves the newest behind the plain ties.
        assert_eq!(place(newest), reach - 1);
        // Out of reach, the oldest keeps its place by recency.
        assert_eq!(place(oldest), reach + 1);
    }

    #[test]
    fn a_search_reuses_the_buffers_of_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let conn = connect(&dir.path().join("memories.sqlite3")).unwrap();
        for n in 0..300 {
            conn.execute(
                "INSERT INTO memories (id,memory_type,category,title,content) VALUES (?1,'fact','tools',?2,?3)",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    format!("Release note {n}"),
                    format!("Write release notes for build {n}")
                ],
            )
            .unwrap();
        }
        let filter = Selection::default().filter().unwrap();
        let mut buffers = Buffers::default();
        let first = rank_with(&conn, &filter, "release notes", 20, &mut buffers).unwrap();
        assert_eq!(first.ids.len(), 300);
        // Room to spare in every buffer: a search that allocated one again
        // would leave it only the room it needs.
        let spare = 100_000;
        buffers.candidates.ids.reserve(spare);
        buffers.found.reserve(spare);
        buffers.scoring.weights.reserve(spare);
        buffers.scoring.scores.reserve(spare);
        buffers.matched.reserve(spare);
        buffers.fused.reserve(spare);
        buffers.by_keyword.reserve(spare);
        buffers.keyword_place.reserve(spare);
        buffers.order.reserve(spare);
        let room = |b: &Buffers| {
            [
                b.candidates.ids.capacity(),
                b.found.capacity(),
                b.scoring.weights.capacity(),
                b.scoring.scores.capacity(),
                b.matched.capacity(),
                b.fused.capacity(),
                b.by_keyword.capacity(),
                b.keyword_place.capacity(),
                b.order.capacity(),
            ]
        };
        let before = room(&buffers);
        let second = rank_with(&conn, &filter, "release notes", 20, &mut buffers).unwrap();
        assert_eq!(second.ids, first.ids);
        assert_eq!(room(&buffers), before, "a buffer was allocated again");
    }

    #[test]
    fn buffers_go_back_to_their_pool_for_the_next_search() {
        let pool = Pool(Mutex::new(Vec::new()));
        let place = {
            let mut first = pool.take();
            first.buffers().scoring.scores.reserve(1000);
            first.buffers().scoring.scores.as_ptr()
        };
        let mut second = pool.take();
        assert_eq!(second.buffers().scoring.scores.as_ptr(), place);
        // Searches at once each take a set of their own.
        let mut third = pool.take();
        assert_ne!(third.buffers().scoring.scores.as_ptr(), place);
    }

    #[test]
    fn the_spread_floor_is_the_one_a_full_sort_gives() {
        let mut rng = Rng(0x00f1_00a5);
        let mut values = Vec::new();
        for length in [0, 2, 3, 4, 7, 100, 1001] {
            let similar: Vec<Option<f32>> = (0..length)
                .map(|i| match rng.next() % 6 {
                    0 => None,
                    1 => Some(0.5),
                    2 if i % 2 == 0 => Some(-0.0),
                    _ => Some((rng.next() % 2000) as f32 / 1000.0 - 1.0),
                })
                .collect();
            let mut sorted: Vec<f32> = similar.iter().flatten().copied().collect();
            let expected = if sorted.len() < SPREAD_SAMPLE {
                f32::NEG_INFINITY
            } else {
                sorted.sort_by(f32::total_cmp);
                let best = sorted[sorted.len() - 1];
                let median = sorted[sorted.len() / 2];
                best - SEMANTIC_SPREAD * (best - median)
            };
            assert_eq!(
                similarity_floor(&similar, &mut values).to_bits(),
                expected.to_bits(),
                "{length}"
            );
        }
    }

    #[test]
    fn recency_orders_as_the_updated_at_text_does() {
        let stamps = [
            "2026-11-01 10:00:00",
            "2026-11-01 09:59:59",
            "2026-11-01 10:00:00.5",
            "2026-11-01T10:00:00Z",
            "2026-11-01 10:00",
            "",
            "édité",
        ];
        let mut candidates = Candidates::default();
        for (n, stamp) in stamps.iter().enumerate() {
            candidates.push(Uuid::new_v4(), false, stamp, (n % 3) as i64);
        }
        for a in 0..stamps.len() {
            for b in 0..stamps.len() {
                assert_eq!(
                    candidates.recency(a).cmp(&candidates.recency(b)),
                    (stamps[a], (a % 3) as i64).cmp(&(stamps[b], (b % 3) as i64)),
                    "{} and {}",
                    stamps[a],
                    stamps[b]
                );
            }
        }
    }
}
