use super::*;
use std::sync::Arc;
use vitagene_genome::Kin1Cassette;

pub(crate) type KinProfileTable = BTreeMap<CellId, Arc<KinProfile>>;

impl Simulation {
    /// Derived identity/kin profile for every live cell at the current state.
    ///
    /// Freeze the masks before any VM lane runs. Group only live cells so
    /// temporary storage is independent of the extinct genome archive. The
    /// per-gene scratch and borrowed mask keys live for just one genome.
    /// Action selectors must use fresh masks after the VM has finished.
    pub(crate) fn kin_profile_table(&self) -> KinProfileTable {
        let mut groups = BTreeMap::<GenomeId, Vec<(CellId, &[bool])>>::new();
        for cell in self.cells.iter().filter(|cell| cell.is_alive()) {
            let mask = self
                .vm_states
                .get(&cell.id)
                .map_or(&[][..], |vm| vm.epigenome.mask());
            groups.entry(cell.genome).or_default().push((cell.id, mask));
        }
        let mut table = BTreeMap::new();
        for (id, cells) in groups {
            let Some(genome) = self.genomes.get(id) else {
                continue;
            };
            let kin1 = Kin1Cassette::decode(genome);
            let mut names = vec![None; genome.genes.len()];
            let mut by_mask = BTreeMap::new();
            for (cell, mask) in cells {
                let mask = &mask[..mask.len().min(genome.genes.len())];
                let profile = by_mask.entry(mask).or_insert_with(|| {
                    let mut markers = Vec::new();
                    for (index, gene) in genome.genes.iter().enumerate() {
                        if mask.get(index).copied().unwrap_or(true) {
                            let name = names[index].get_or_insert_with(|| {
                                crate::surface::marker_fingerprint(&gene.name)
                            });
                            markers.push(*name);
                        }
                    }
                    Arc::new(KinProfile {
                        kin1,
                        surface: SurfaceMarkers::from_marker_ids(markers),
                    })
                });
                table.insert(cell, Arc::clone(profile));
            }
        }
        table
    }

    /// Resolve against the live, post-VM genomes for this action only. HGT
    /// can replace a genome and remap its mask between consecutive actions.
    /// KIN1/KIN1 pairs require no active marker fingerprints at all.
    pub(super) fn selector_relatedness(&self, source: &Cell) -> impl FnMut(CellId) -> i32 + '_ {
        let id = source.id;
        let own = self
            .genomes
            .get(source.genome)
            .filter(|_| source.is_alive());
        let cassette = own.and_then(Kin1Cassette::decode);
        let mut surface = None;
        move |other| {
            let Some(own) = own else { return 0 };
            let Some(target) = self
                .cells
                .get(other)
                .filter(|cell| cell.is_alive())
                .and_then(|cell| self.genomes.get(cell.genome))
            else {
                return 0;
            };
            if let Some(a) = cassette
                && let Some(b) = Kin1Cassette::decode(target)
            {
                return a.similarity_q16(&b);
            }
            let markers = surface.get_or_insert_with(|| self.active_markers(id, own));
            markers.similarity_q16(&self.active_markers(other, target))
        }
    }

    fn active_markers(&self, id: CellId, genome: &Genome) -> SurfaceMarkers {
        let default = vitagene_genevm::Epigenome::default();
        let mask = self.vm_states.get(&id).map_or(&default, |vm| &vm.epigenome);
        SurfaceMarkers::from_genome(genome, mask)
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
            Some(&self.obstructions),
            Some(&self.reinforcements),
            Some(tissue::TissueContext {
                bonds: &self.bonds,
                traces: &self.tissue,
                cadence: self.config.cadence,
            }),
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
