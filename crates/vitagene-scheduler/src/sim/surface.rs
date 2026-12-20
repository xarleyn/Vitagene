use super::*;
impl Simulation {
    /// Derived identity/kin profile for every live cell at the current state.
    ///
    /// Built once per VM phase in O(1) per cell from its genome and effective
    /// epigenome; shared by sensing and selectors of that phase.
    pub(crate) fn kin_profile_table(&self) -> BTreeMap<CellId, KinProfile> {
        let mut table = BTreeMap::new();
        for cell in self.cells.iter() {
            if !cell.is_alive() {
                continue;
            }
            let Some(genome) = self.genomes.get(cell.genome) else {
                continue;
            };
            let profile = match self.vm_states.get(&cell.id) {
                Some(vm) => KinProfile::from_genome(genome, &vm.epigenome),
                None => KinProfile::from_genome(genome, &vitagene_genevm::Epigenome::default()),
            };
            table.insert(cell.id, profile);
        }
        table
    }
    /// Surface marker set of one live cell, or `None` if it is absent/dead.
    pub fn surface_markers(&self, id: CellId) -> Option<SurfaceMarkers> {
        Some(self.kin_profile(id)?.surface().clone())
    }
    /// Derived identity/kin profile of one live cell.
    pub fn kin_profile(&self, id: CellId) -> Option<KinProfile> {
        let cell = self.cells.get(id).filter(|cell| cell.is_alive())?;
        let genome = self.genomes.get(cell.genome)?;
        Some(match self.vm_states.get(&id) {
            Some(vm) => KinProfile::from_genome(genome, &vm.epigenome),
            None => KinProfile::from_genome(genome, &vitagene_genevm::Epigenome::default()),
        })
    }
    /// Canonical 32-byte digest of one cell's active surface markers.
    pub fn surface_identity_hash(&self, id: CellId) -> Option<[u8; 32]> {
        Some(self.surface_markers(id)?.identity_hash())
    }
    /// Pairwise Q16.16 Jaccard similarity of two live cells' active markers.
    pub fn surface_similarity_q16(&self, a: CellId, b: CellId) -> Option<i32> {
        Some(
            self.surface_markers(a)?
                .similarity_q16(&self.surface_markers(b)?),
        )
    }
    /// Pairwise Q16.16 relatedness of two live cells: `KIN1` similarity when
    /// both genomes carry a valid cassette, otherwise surface Jaccard fallback.
    pub fn relatedness_q16(&self, a: CellId, b: CellId) -> Option<i32> {
        Some(self.kin_profile(a)?.relatedness_q16(&self.kin_profile(b)?))
    }
    /// Complete live VM inputs, including kin, configured radii and reception
    /// through bonds. Only profiles inside this cell's local scan are needed.
    pub fn sense_inputs(&self, id: CellId) -> Option<SenseInputs> {
        let cell = self.cells.get(id).filter(|cell| cell.is_alive())?;
        let own = self.kin_profile(id)?;
        Some(sense_inputs_for_context(
            &self.world,
            cell,
            self.tick,
            self.config.ruleset,
            self.config.mechanics.surface_sensor_radius,
            self.config.mechanics.kin_relatedness_threshold_q16,
            Some(|other| Some(own.relatedness_q16(&self.kin_profile(other)?))),
            self.transmission_receive_input(id),
            SensorReads::ALL,
        ))
    }
    /// True when any additive surface config or compatibility activity exists.
    pub(crate) fn surface_extension_active(&self) -> bool {
        !crate::config::surface_config_is_default(&self.config)
            || self.counters.surface_compatibility_rejections != 0
            || self.counters.attach_surface_rejections != 0
            || self.counters.exchange_surface_rejections != 0
            || self.counters.immune_rejections != 0
    }
    /// Records one marker-compatibility/immune rejection. The caller already
    /// decided the action is rejected; this updates counters, capture and the
    /// generic rejected-action counter exactly once.
    pub(super) fn record_surface_rejection(
        &mut self,
        source: CellId,
        target: CellId,
        action: CompatibilityAction,
        similarity_raw: i32,
        threshold_raw: i32,
    ) {
        self.counters.surface_compatibility_rejections = self
            .counters
            .surface_compatibility_rejections
            .saturating_add(1);
        match action {
            CompatibilityAction::Attach => {
                self.counters.attach_surface_rejections =
                    self.counters.attach_surface_rejections.saturating_add(1);
            }
            CompatibilityAction::Exchange => {
                self.counters.exchange_surface_rejections =
                    self.counters.exchange_surface_rejections.saturating_add(1);
            }
            CompatibilityAction::Puncture | CompatibilityAction::Digest => {
                self.counters.immune_rejections = self.counters.immune_rejections.saturating_add(1);
            }
        }
        self.tick_capture.compatibility_rejections.push(
            crate::capture::CapturedCompatibilityRejection {
                source,
                target,
                action,
                similarity_raw,
                threshold_raw,
            },
        );
        self.reject_mechanical_action();
    }
    /// Returns `true` when the configured receptor-compatibility rule allows
    /// the action; when rejected, records counters and compatibility capture.
    pub(super) fn surface_compatibility_allows(
        &mut self,
        source: CellId,
        target: CellId,
        action: CompatibilityAction,
        threshold_raw: i32,
    ) -> bool {
        if !self.config.mechanics.surface_compatibility_enabled {
            return true;
        }
        let similarity_raw = self.relatedness_q16(source, target).unwrap_or(0);
        if similarity_raw >= threshold_raw {
            return true;
        }
        self.record_surface_rejection(source, target, action, similarity_raw, threshold_raw);
        false
    }
}
