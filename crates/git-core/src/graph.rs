use crate::types::GraphRow;

#[derive(Debug, Clone)]
struct ActiveLane {
    expected_hash: String,
    color_idx: usize,
}

/// Compute topological branch lanes & edge connections for a top-down commit list
/// (`git log --topo-order`).
pub fn compute_commit_graph(commits: &[(String, Vec<String>)]) -> Vec<GraphRow> {
    let mut active: Vec<Option<ActiveLane>> = Vec::new();
    let mut next_color: usize = 0;
    let mut rows = Vec::with_capacity(commits.len());

    for (hash, parents) in commits {
        // Find all active lanes expecting this commit hash.
        let matching_lanes: Vec<usize> = active
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| {
                slot.as_ref()
                    .and_then(|l| (l.expected_hash == *hash).then_some(i))
            })
            .collect();

        let (lane, lane_color) = if let Some(&first_lane) = matching_lanes.first() {
            let color = active[first_lane]
                .as_ref()
                .map(|l| l.color_idx)
                .unwrap_or(0);
            (first_lane, color)
        } else {
            let color = next_color;
            next_color = next_color.wrapping_add(1);
            let slot_idx = if let Some(free) = active.iter().position(|s| s.is_none()) {
                active[free] = Some(ActiveLane {
                    expected_hash: hash.clone(),
                    color_idx: color,
                });
                free
            } else {
                active.push(Some(ActiveLane {
                    expected_hash: hash.clone(),
                    color_idx: color,
                }));
                active.len() - 1
            };
            (slot_idx, color)
        };

        let mut incoming_edges = Vec::new();
        for &m_lane in &matching_lanes {
            if let Some(info) = &active[m_lane] {
                incoming_edges.push((m_lane, info.color_idx));
            }
            if m_lane != lane {
                active[m_lane] = None;
            }
        }

        // Lanes that continue vertically without touching this commit.
        let mut pass_through_lanes = Vec::new();
        for (idx, slot) in active.iter().enumerate() {
            if idx != lane
                && let Some(info) = slot
            {
                pass_through_lanes.push((idx, info.color_idx));
            }
        }

        // Assign parents to outgoing lanes.
        let mut outgoing_edges = Vec::new();
        if parents.is_empty() {
            active[lane] = None;
        } else {
            // First parent continues in the current lane (if not already tracked elsewhere).
            let first_parent = &parents[0];
            if let Some(existing) = active.iter().enumerate().find_map(|(i, s)| {
                (i != lane
                    && s.as_ref()
                        .is_some_and(|l| l.expected_hash == *first_parent))
                .then_some(i)
            }) {
                let c = active[existing].as_ref().map(|l| l.color_idx).unwrap_or(lane_color);
                outgoing_edges.push((existing, c));
                active[lane] = None;
            } else {
                active[lane] = Some(ActiveLane {
                    expected_hash: first_parent.clone(),
                    color_idx: lane_color,
                });
                outgoing_edges.push((lane, lane_color));
            }

            // Additional parents (merge commits) get existing or newly allocated lanes.
            for parent in parents.iter().skip(1) {
                if let Some(existing) = active.iter().enumerate().find_map(|(i, s)| {
                    s.as_ref()
                        .is_some_and(|l| l.expected_hash == *parent)
                        .then_some(i)
                }) {
                    let c = active[existing].as_ref().map(|l| l.color_idx).unwrap_or(0);
                    outgoing_edges.push((existing, c));
                } else {
                    let color = next_color;
                    next_color = next_color.wrapping_add(1);
                    let target_lane = if let Some(free) = active.iter().position(|s| s.is_none()) {
                        active[free] = Some(ActiveLane {
                            expected_hash: parent.clone(),
                            color_idx: color,
                        });
                        free
                    } else {
                        active.push(Some(ActiveLane {
                            expected_hash: parent.clone(),
                            color_idx: color,
                        }));
                        active.len() - 1
                    };
                    outgoing_edges.push((target_lane, color));
                }
            }
        }

        // Trim trailing empty slots so graph stays compact.
        while active.last().is_some_and(|s| s.is_none()) {
            active.pop();
        }

        let max_lanes = active
            .len()
            .max(lane + 1)
            .max(
                incoming_edges
                    .iter()
                    .map(|(l, _)| l + 1)
                    .max()
                    .unwrap_or(0),
            )
            .max(
                outgoing_edges
                    .iter()
                    .map(|(l, _)| l + 1)
                    .max()
                    .unwrap_or(0),
            );

        rows.push(GraphRow {
            lane,
            lane_color,
            pass_through_lanes,
            outgoing_edges,
            incoming_edges,
            max_lanes,
        });
    }

    rows
}
