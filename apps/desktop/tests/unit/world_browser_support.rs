use super::*;

impl LineageLayout {
    /// Deterministic golden text dump for tests/golden views.
    pub(crate) fn golden_dump(&self, lang: Language) -> String {
        let mut out = String::new();
        out.push_str(&format!("LAYOUT: {}\n", tr(lang, "wb.lineage.layout_note")));
        out.push_str(&format!(
            "COLUMNS: {} · VERTICAL_EDGES: {} · HGT_EDGES: {}\n",
            self.columns.len(),
            self.vertical_edge_count,
            self.hgt_edge_count
        ));
        for column in &self.columns {
            out.push_str(&format!("{}\n", column.header));
            for node_id in &column.node_ids {
                if let Some(node) = self.nodes.iter().find(|node| node.lineage_id == *node_id) {
                    out.push_str(&format!("  {}\n", node.label));
                }
            }
        }
        for edge in &self.edges {
            out.push_str(&format!("{}\n", edge.label));
        }
        out
    }
}
