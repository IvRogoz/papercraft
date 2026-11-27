use super::*;

impl Papercraft {
    /// Greedily join separate islands without introducing self-intersections.
    /// Existing joins are preserved; callers can undo the returned joins in reverse order.
    pub fn auto_unfold(&mut self) -> Vec<(JoinResult, FlapSide)> {
        let edges: Vec<_> = self.model.edges().map(|(index, _)| index).collect();
        let mut joins = Vec::new();

        loop {
            let before = joins.len();
            for &index in &edges {
                let previous = self.edges[usize::from(index)];
                let RealEdgeStatus::Cut(flap) = previous else {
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
                    self.edges[usize::from(index)] = previous;
                } else {
                    joins.push((join, flap));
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
        for (join, flap) in joins.iter().rev() {
            craft.edge_undo_join(join);
            craft.edges[usize::from(join.i_edge)] = RealEdgeStatus::Cut(*flap);
        }
        assert_eq!(craft.edges, before);
    }
}
