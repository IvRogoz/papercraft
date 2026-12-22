use super::*;

impl Papercraft {
    /// Greedily join separate islands without introducing self-intersections.
    /// Existing joins are preserved; callers can undo the returned joins in reverse order.
    pub fn auto_unfold(&mut self) -> Vec<JoinResult> {
        let edges: Vec<_> = self.model.edges().map(|(index, _)| index).collect();
        let mut joins = Vec::new();

        loop {
            let before = joins.len();
            for &index in &edges {
                let RealEdgeStatus::Cut(_) = self.edges[usize::from(index)] else {
                    continue;
                };
                let (face, other) = self.model[index].faces();
                let Some(other) = other else { continue };
                if self.island_by_face(face) == self.island_by_face(other) {
                    continue;
                }
                let Some(join) = self.edge_join(index, Some(face)) else {
                    continue;
                };
                if self.island_is_self_intersecting(self.island_by_face(face)) {
                    self.edge_undo_join(&join);
                } else {
                    joins.push(join);
                }
            }
            if joins.len() == before {
                return joins;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_join_restores_hidden_and_reversed_tabs() {
        let file = std::io::Cursor::new(include_bytes!("../../../examples/die.craft"));
        let mut craft = Papercraft::load(file).unwrap();
        let edge = craft.model.edges().map(|(edge, _)| edge)
            .find(|&edge| craft.edge_status(edge) == EdgeStatus::Joined)
            .unwrap();
        craft.edge_cut(edge, None).unwrap();
        for flap in [FlapSide::True, FlapSide::Hidden] {
            craft.edge_toggle_flap(edge, EdgeToggleFlapAction::Set(flap)).unwrap();
            let join = craft.edge_join(edge, None).unwrap();
            craft.edge_undo_join(&join);
            assert_eq!(craft.edge_status(edge), EdgeStatus::Cut(flap));
        }
    }

    #[test]
    fn unfolds_cut_die_and_undoes_joins() {
        let file = std::io::Cursor::new(include_bytes!("../../../examples/die.craft"));
        let mut craft = Papercraft::load(file).unwrap();
        let edges: Vec<_> = craft.model.edges().map(|(index, _)| index).collect();
        for &edge in &edges {
            if matches!(
                craft.edge_status(edge),
                EdgeStatus::Joined | EdgeStatus::SoftHidden
            ) {
                craft.edge_cut(edge, None);
            }
        }
        let before = craft.edges.clone();
        let joins = craft.auto_unfold();
        assert!(!joins.is_empty());
        assert!(
            craft
                .islands()
                .all(|(key, _)| !craft.island_is_self_intersecting(key))
        );
        for join in joins.iter().rev() {
            craft.edge_undo_join(join);
        }
        assert_eq!(craft.edges, before);
    }
}
