//! Incremental tree patch reconciliation for live Tern Surface Protocol (TSP) surfaces.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{TspLiveError, TspLiveLimits};
use crate::tsp::{
    SurfaceRegion, TspFrame, TspVerb, sanitize_json_value, sanitize_single_line,
    sanitize_terminal_text,
};

/// Virtual DOM node described by the live TSP reconciler.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TspNode {
    pub id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Self>,
}

impl TspNode {
    /// Construct a new TSP node with an identifier and widget kind.
    pub fn new(id: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            props: BTreeMap::new(),
            text: None,
            children: Vec::new(),
        }
    }

    /// Attach a primary text payload to the node.
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Insert a JSON property into the node.
    pub fn with_prop(mut self, key: impl Into<String>, value: Value) -> Self {
        self.props.insert(key.into(), value);
        self
    }

    /// Append a child node.
    pub fn with_child(mut self, child: Self) -> Self {
        self.children.push(child);
        self
    }

    /// Replace all child nodes.
    pub fn with_children(mut self, children: Vec<Self>) -> Self {
        self.children = children;
        self
    }
}

/// Minimal incremental tree mutation emitted by [`TspPatchReconciler`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TspPatchOp {
    Add {
        parent_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before_id: Option<String>,
        node: TspNode,
    },
    Remove {
        node_id: String,
    },
    SetProps {
        node_id: String,
        props: BTreeMap<String, Value>,
    },
    TextAppend {
        node_id: String,
        suffix: String,
    },
    TextReplace {
        node_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    Move {
        parent_id: String,
        node_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before_id: Option<String>,
    },
}

/// Result of reconciling one semantic surface region against its previous committed tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TspPatchBatch {
    pub region: SurfaceRegion,
    pub ops: Vec<TspPatchOp>,
    pub referenced_blobs: Vec<String>,
}

impl TspPatchBatch {
    /// Whether reconciliation produced zero mutation operations.
    pub const fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }
}

/// Staged reconciliation result awaiting atomic commit after wire/APC encoding succeeds.
#[derive(Debug, Clone)]
pub(crate) struct StagedReconcile {
    region_key: RegionKey,
    clean_next: Vec<TspNode>,
    batch: TspPatchBatch,
    frame: Option<TspFrame>,
}

impl StagedReconcile {
    pub(crate) fn take_frame(&mut self) -> Option<TspFrame> {
        self.frame.take()
    }

    pub(crate) fn referenced_blobs(&self) -> &[String] {
        &self.batch.referenced_blobs
    }
}

/// Stateful incremental tree reconciler maintaining bounded snapshots per [`SurfaceRegion`].
#[derive(Debug, Clone)]
pub struct TspPatchReconciler {
    limits: TspLiveLimits,
    regions: BTreeMap<RegionKey, Vec<TspNode>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum RegionKey {
    Main,
    Dock,
    Layer,
}

impl RegionKey {
    const fn from_region(region: SurfaceRegion) -> Self {
        match region {
            SurfaceRegion::Main => Self::Main,
            SurfaceRegion::Dock => Self::Dock,
            SurfaceRegion::Layer => Self::Layer,
        }
    }

    const fn wire_parent_id(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Dock => "dock",
            Self::Layer => "layer",
        }
    }
}

impl Default for TspPatchReconciler {
    fn default() -> Self {
        Self::new(TspLiveLimits::default())
    }
}

impl TspPatchReconciler {
    /// Construct a reconciler enforcing `limits`.
    pub fn new(limits: TspLiveLimits) -> Self {
        Self {
            limits: limits.sanitized(),
            regions: BTreeMap::new(),
        }
    }

    /// Last committed sanitized node tree for `region`.
    pub fn snapshot(&self, region: SurfaceRegion) -> &[TspNode] {
        self.regions
            .get(&RegionKey::from_region(region))
            .map_or(&[], Vec::as_slice)
    }

    /// Clear retained state for `region` (e.g., before a full resync).
    pub fn reset_region(&mut self, region: SurfaceRegion) {
        self.regions.remove(&RegionKey::from_region(region));
    }

    /// Clear retained state for all three surface regions.
    pub fn reset_all(&mut self) {
        self.regions.clear();
    }

    /// Stage reconciliation and frame construction without mutating the committed region snapshot.
    pub(crate) fn stage_reconcile_to_frame(
        &self,
        surface_id: &str,
        region: SurfaceRegion,
        next_roots: &[TspNode],
    ) -> Result<StagedReconcile, TspLiveError> {
        let (region_key, clean_next, batch) = self.compute_reconcile(region, next_roots)?;
        let frame = if batch.is_empty() {
            None
        } else {
            Some(self.to_patch_frame(surface_id, &batch)?)
        };
        Ok(StagedReconcile {
            region_key,
            clean_next,
            batch,
            frame,
        })
    }

    /// Commit a previously staged reconciliation snapshot into this reconciler.
    pub(crate) fn commit_staged(&mut self, staged: StagedReconcile) {
        self.regions.insert(staged.region_key, staged.clean_next);
    }

    /// Reconcile `next_roots` against `region` AND validate/build the wire [`TspFrame`] atomically,
    /// leaving the committed snapshot untouched if frame byte bounds are exceeded (`CS-37`).
    pub fn reconcile_to_frame(
        &mut self,
        surface_id: &str,
        region: SurfaceRegion,
        next_roots: &[TspNode],
    ) -> Result<(TspPatchBatch, Option<TspFrame>), TspLiveError> {
        let staged = self.stage_reconcile_to_frame(surface_id, region, next_roots)?;
        let StagedReconcile {
            region_key,
            clean_next,
            batch,
            frame,
        } = staged;
        self.regions.insert(region_key, clean_next);
        Ok((batch, frame))
    }

    /// Reconcile `next_roots` against the previously committed tree for `region`, returning a
    /// minimal bounded [`TspPatchBatch`].
    ///
    /// Sanitizes all IDs, kinds, text, and prop values (`CS-55`) and enforces node count, depth,
    /// and operation caps (`CS-37`) before committing the new snapshot.
    pub fn reconcile(
        &mut self,
        region: SurfaceRegion,
        next_roots: &[TspNode],
    ) -> Result<TspPatchBatch, TspLiveError> {
        let (region_key, clean_next, batch) = self.compute_reconcile(region, next_roots)?;
        self.regions.insert(region_key, clean_next);
        Ok(batch)
    }

    fn compute_reconcile(
        &self,
        region: SurfaceRegion,
        next_roots: &[TspNode],
    ) -> Result<(RegionKey, Vec<TspNode>, TspPatchBatch), TspLiveError> {
        let mut node_count = 0usize;
        let mut seen_ids = BTreeSet::new();
        let mut referenced_blobs = BTreeSet::new();
        let mut clean_next = Vec::with_capacity(next_roots.len());

        for root in next_roots {
            clean_next.push(sanitize_and_validate_node(
                root,
                1,
                &self.limits,
                &mut node_count,
                &mut seen_ids,
                &mut referenced_blobs,
            )?);
        }

        let region_key = RegionKey::from_region(region);
        let prev_roots = self.regions.get(&region_key).map_or(&[][..], Vec::as_slice);
        let mut ops = Vec::new();
        diff_children(
            region_key.wire_parent_id(),
            prev_roots,
            &clean_next,
            &self.limits,
            &mut ops,
        )?;

        Ok((
            region_key,
            clean_next,
            TspPatchBatch {
                region,
                ops,
                referenced_blobs: referenced_blobs.into_iter().collect(),
            },
        ))
    }

    /// Wrap a [`TspPatchBatch`] into a wire [`TspFrame`], verifying serialized payload byte bounds
    /// using a bounded counting writer (`CS-37`) without allocating an unbounded buffer.
    pub fn to_patch_frame(
        &self,
        surface_id: &str,
        batch: &TspPatchBatch,
    ) -> Result<TspFrame, TspLiveError> {
        let clean_surface = sanitize_single_line(surface_id);
        let body = json!({
            "surface_id": clean_surface,
            "ops": batch.ops,
            "blobs": batch.referenced_blobs,
        });
        let mut counter = BoundedByteCounter::new(self.limits.max_frame_bytes);
        if let Err(err) = serde_json::to_writer(&mut counter, &body) {
            if counter.overflowed {
                return Err(TspLiveError::FrameLimitExceeded {
                    size: counter.written,
                    limit: self.limits.max_frame_bytes,
                });
            }
            return Err(TspLiveError::Codec(crate::tsp::TspError::Json(
                err.to_string(),
            )));
        }
        Ok(TspFrame::for_region(TspVerb::Patch, batch.region, body))
    }
}

struct BoundedByteCounter {
    written: usize,
    limit: usize,
    overflowed: bool,
}

impl BoundedByteCounter {
    const fn new(limit: usize) -> Self {
        Self {
            written: 0,
            limit,
            overflowed: false,
        }
    }
}

impl std::io::Write for BoundedByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let next = self.written.saturating_add(buf.len());
        self.written = next;
        if next > self.limit {
            self.overflowed = true;
            return Err(std::io::Error::other("TSP frame byte limit exceeded"));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn sanitize_and_validate_node(
    node: &TspNode,
    depth: usize,
    limits: &TspLiveLimits,
    node_count: &mut usize,
    seen_ids: &mut BTreeSet<String>,
    referenced_blobs: &mut BTreeSet<String>,
) -> Result<TspNode, TspLiveError> {
    if depth > limits.max_tree_depth {
        return Err(TspLiveError::NodeDepthExceeded {
            depth,
            limit: limits.max_tree_depth,
        });
    }
    let next_count = node_count
        .checked_add(1)
        .ok_or(TspLiveError::NodeCountExceeded {
            count: usize::MAX,
            limit: limits.max_tree_nodes,
        })?;
    if next_count > limits.max_tree_nodes {
        return Err(TspLiveError::NodeCountExceeded {
            count: next_count,
            limit: limits.max_tree_nodes,
        });
    }
    *node_count = next_count;

    let clean_id = sanitize_single_line(&node.id);
    if clean_id.is_empty() {
        return Err(TspLiveError::InvalidNodeId(
            "TSP node id must not be empty after sanitization".to_owned(),
        ));
    }
    if !seen_ids.insert(clean_id.clone()) {
        return Err(TspLiveError::DuplicateNodeId(clean_id));
    }

    let clean_kind = sanitize_single_line(&node.kind);
    let clean_kind = if clean_kind.is_empty() {
        "box".to_owned()
    } else {
        clean_kind
    };

    let mut clean_props = BTreeMap::new();
    for (key, value) in &node.props {
        let clean_key = sanitize_single_line(key);
        if clean_key.is_empty() {
            continue;
        }
        let clean_val = sanitize_json_value(value);
        if clean_key == "blob" {
            if let Some(blob_id) = clean_val.as_str() {
                let trimmed = sanitize_single_line(blob_id);
                if !trimmed.is_empty() {
                    referenced_blobs.insert(trimmed);
                }
            }
        }
        clean_props.insert(clean_key, clean_val);
    }

    let clean_text = node.text.as_deref().map(sanitize_terminal_text);
    let mut clean_children = Vec::with_capacity(node.children.len());
    for child in &node.children {
        clean_children.push(sanitize_and_validate_node(
            child,
            depth.saturating_add(1),
            limits,
            node_count,
            seen_ids,
            referenced_blobs,
        )?);
    }

    Ok(TspNode {
        id: clean_id,
        kind: clean_kind,
        props: clean_props,
        text: clean_text,
        children: clean_children,
    })
}

fn push_op(
    ops: &mut Vec<TspPatchOp>,
    op: TspPatchOp,
    limits: &TspLiveLimits,
) -> Result<(), TspLiveError> {
    let next_len = ops.len().saturating_add(1);
    if next_len > limits.max_patch_ops {
        return Err(TspLiveError::PatchLimitExceeded {
            count: next_len,
            limit: limits.max_patch_ops,
        });
    }
    ops.push(op);
    Ok(())
}

fn diff_children(
    parent_id: &str,
    prev: &[TspNode],
    next: &[TspNode],
    limits: &TspLiveLimits,
    ops: &mut Vec<TspPatchOp>,
) -> Result<(), TspLiveError> {
    let prev_map: BTreeMap<&str, (usize, &TspNode)> = prev
        .iter()
        .enumerate()
        .map(|(idx, node)| (node.id.as_str(), (idx, node)))
        .collect();
    let next_map: BTreeMap<&str, &TspNode> =
        next.iter().map(|node| (node.id.as_str(), node)).collect();

    // 1. Remove children that no longer exist or changed widget kind.
    for old_node in prev {
        let should_remove = match next_map.get(old_node.id.as_str()) {
            None => true,
            Some(new_node) => new_node.kind != old_node.kind,
        };
        if should_remove {
            push_op(
                ops,
                TspPatchOp::Remove {
                    node_id: old_node.id.clone(),
                },
                limits,
            )?;
        }
    }

    // Track the surviving previous order to emit minimal Move operations.
    let mut surviving_prev_order: Vec<&str> = prev
        .iter()
        .filter(|old_node| {
            next_map
                .get(old_node.id.as_str())
                .is_some_and(|new_node| new_node.kind == old_node.kind)
        })
        .map(|node| node.id.as_str())
        .collect();

    // 2. Diff props, text, and descendants on surviving nodes in place.
    for new_node in next {
        if let Some((_, old_node)) = prev_map
            .get(new_node.id.as_str())
            .filter(|(_, old_node)| old_node.kind == new_node.kind)
        {
            diff_node_in_place(old_node, new_node, limits, ops)?;
        }
    }

    // 3. Reorder surviving nodes FIRST using `desired_surviving` anchors so the DOM holds all
    // surviving siblings in their final relative order before inserting new nodes.
    let desired_surviving: Vec<&str> = next
        .iter()
        .filter(|new_node| {
            prev_map
                .get(new_node.id.as_str())
                .is_some_and(|(_, old_node)| old_node.kind == new_node.kind)
        })
        .map(|node| node.id.as_str())
        .collect();

    if surviving_prev_order != desired_surviving {
        for idx in (0..desired_surviving.len()).rev() {
            let Some(&node_id) = desired_surviving.get(idx) else {
                continue;
            };
            let current_pos = surviving_prev_order.iter().position(|&id| id == node_id);
            if current_pos != Some(idx) {
                if let Some(pos) = current_pos {
                    surviving_prev_order.remove(pos);
                }
                let insert_at = idx.min(surviving_prev_order.len());
                surviving_prev_order.insert(insert_at, node_id);

                let before_id = desired_surviving
                    .get(idx.saturating_add(1))
                    .map(|&sibling_id| sibling_id.to_owned());
                push_op(
                    ops,
                    TspPatchOp::Move {
                        parent_id: parent_id.to_owned(),
                        node_id: node_id.to_owned(),
                        before_id,
                    },
                    limits,
                )?;
            }
        }
    }

    // 4. Insert newly added (or kind-replaced) children from back to front so `before_id` always
    // points to an already-ordered surviving or previously inserted sibling.
    let mut next_sibling_id: Option<String> = None;
    for new_node in next.iter().rev() {
        let is_surviving = prev_map
            .get(new_node.id.as_str())
            .is_some_and(|(_, old_node)| old_node.kind == new_node.kind);
        if !is_surviving {
            push_op(
                ops,
                TspPatchOp::Add {
                    parent_id: parent_id.to_owned(),
                    before_id: next_sibling_id.clone(),
                    node: new_node.clone(),
                },
                limits,
            )?;
        }
        next_sibling_id = Some(new_node.id.clone());
    }

    Ok(())
}

fn diff_node_in_place(
    old_node: &TspNode,
    new_node: &TspNode,
    limits: &TspLiveLimits,
    ops: &mut Vec<TspPatchOp>,
) -> Result<(), TspLiveError> {
    let mut changed_props = BTreeMap::new();
    for (key, new_val) in &new_node.props {
        if old_node.props.get(key) != Some(new_val) {
            changed_props.insert(key.clone(), new_val.clone());
        }
    }
    for old_key in old_node.props.keys() {
        if !new_node.props.contains_key(old_key) {
            changed_props.insert(old_key.clone(), Value::Null);
        }
    }
    if !changed_props.is_empty() {
        push_op(
            ops,
            TspPatchOp::SetProps {
                node_id: new_node.id.clone(),
                props: changed_props,
            },
            limits,
        )?;
    }

    if old_node.text != new_node.text {
        match (&old_node.text, &new_node.text) {
            (Some(old_text), Some(new_text)) if new_text.starts_with(old_text.as_str()) => {
                if let Some(suffix) = new_text.get(old_text.len()..) {
                    if !suffix.is_empty() {
                        push_op(
                            ops,
                            TspPatchOp::TextAppend {
                                node_id: new_node.id.clone(),
                                suffix: suffix.to_owned(),
                            },
                            limits,
                        )?;
                    }
                }
            }
            _ => {
                push_op(
                    ops,
                    TspPatchOp::TextReplace {
                        node_id: new_node.id.clone(),
                        text: new_node.text.clone(),
                    },
                    limits,
                )?;
            }
        }
    }

    diff_children(
        &new_node.id,
        &old_node.children,
        &new_node.children,
        limits,
        ops,
    )
}
