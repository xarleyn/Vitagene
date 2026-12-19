; g0_phototroph.asm — minimal viable phototroph for the v1 headless vertical slice
;
; ISA: v1 (45 opcodes), VGEN format 1, 7 instructions total.
;
; METABOLIC CHANNEL IDS
;   In ISA v1, SYNTHESIZE/CONVERT operand channel bytes are passed to the
;   scheduler's metabolism namespace (vitagene-metabolism::resource):
;       0 = N (nutrients)   1 = F (organic fuel)   2 = B (biomass)
;       3 = M (membrane)    4 = D (detritus)       5 = X (toxin)
;   The genome assembler accepts numeric channel ids 0..15, so this genome
;   uses numeric ids for F/B/M (the ISA Channel enum only names Nutrients=0,
;   Toxins=5, Biomass=6; id 6 is NOT the metabolism Biomass channel).
;
; GENES AND COSTS (u scale, 1u = 256 raw, 1E = 65,536 raw; VM tick = 30 Hz)
;   Init (PRIORITY 20, runs once per cell):
;     LOAD R0, #1       2u  load Q16.16 1.0 (one quantum amount) into R0
;     SILENCE Init      2u  clear own epigenome mask bit; never runs again
;     Activation 1u; registers persist across VM ticks and are NOT inherited
;     by daughters, so each newborn cell runs Init once on its first VM tick.
;
;   Metabolize (PRIORITY 10, 1u activation + 3*2u = 7u per VM tick = 210u/s):
;     CONVERT R0, 0, 1         reaction 0 (photosynthesis): 1q N + 1 light
;                              accumulator unit -> 1q F, free energy +96u,
;                              heat 16u, external light input 176u. The light
;                              accumulator gains I (<=1.0) per 10 Hz metabolic
;                              tick, so at full light one quantum runs per
;                              metabolic tick.
;     SYNTHESIZE 2, R0         reaction 3 (biomass synthesis): 1q F -> 1q B,
;                              heat 16u (potential 64u -> 48u, no energy gain).
;     SYNTHESIZE 3, R0         reaction 4 (membrane synthesis): 1q F -> 1q M,
;                              heat 16u.
;   At most one quantum per reaction kind runs per cell per 10 Hz metabolic
;   tick; the scheduler deduplicates the three VM ticks in each metabolic
;   window and processes reactions in catalog order 0 (photo) -> 3 (B) -> 4 (M).
;   Each photo quantum yields 1q F which is converted to structure: starting
;   B=8q, M=4q grow by +8q B to the 16q capacity, then reaction 3 is rejected
;   (StorageFull, no cost) and the F goes to M until the 8q capacity is full.
;   F is not respired; its chemical potential stays in the cell's matter.
;
;   Reproduce (PRIORITY 0, promoter WHEN ENERGY >= 1500):
;     REPLICATE         VM 2u; physical copy cost 64u + L*u = 71u for L=7,
;                       charged by CellStore::start_replication, reserving
;                       8q B + 4q M for the daughter; copy takes 2 base ticks.
;     DIVIDE            VM 2u; physical division cost 64u when ReadyToDivide.
;   Activation + 2u + 2u = 5u per VM tick while the promoter holds (0u while
;   gated off). The promoter threshold 1500u is slightly below the 1536u
;   CellStore replication energy threshold so DIVIDE keeps being emitted after
;   replication copying lowers cell energy, instead of waiting for energy to
;   climb back to 1536u. The scheduler validates REPLICATE against the real
;   CellStore preconditions (energy >= 1536u, B >= 16q, M >= 8q) and rejects it
;   without side effects if they are not met. A DIVIDE intent is accepted once
;   replication is ReadyToDivide (including the tick the copy completes, when
;   the scheduler advances the state machine on validation); the evolution
;   phase then plans a free adjacent position and calls CellStore::divide,
;   charging 64u and splitting remaining energy/free pools. Each daughter keeps
;   B=8q/M=4q and repeats the cycle (fresh R0=0, Init active, Reproduce gated).
;
;   Basal maintenance is 1u per base tick (60u/s). With full light and local
;   nutrients the cell reaches 1536u at about tick 98-100 and first divides at
;   tick 100 in the default world. In darkness or after nutrient depletion
;   energy falls below maintenance and the cell dies (MaintenanceUnpaid),
;   returning B/M/F/D to local detritus, N to the Nutrients field, X to the
;   Toxins field, and remaining energy to heat per ADR-0009.

; PHN1 phenotype cassette (VIT-85): green-cyan round. Visual demonstration
; only: noncoding bytes are never executed by GeneVM and do not change
; behaviour in the cosmetic-only phenotype contract (VIT-82/85).
NONCODING PHN1 WARM 0.5 COOL 0.75 DARK 0 SAT 0.75 WALL 0.25 WAVINESS 0 SHAPE Round PARAM 0

GENE Init PRIORITY 20
    LOAD R0, #1            ; Q16.16 1.0: one quantum (1q) reaction amount
    SILENCE Init           ; run once per cell; R0 persists across VM ticks
END

GENE Metabolize PRIORITY 10
    CONVERT R0, 0, 1       ; reaction 0: 1q N -> 1q F (photosynthesis, needs light accumulator 1.0)
    SYNTHESIZE 2, R0       ; reaction 3: 1q F -> 1q B (biomass)
    SYNTHESIZE 3, R0       ; reaction 4: 1q F -> 1q M (membrane)
END

GENE Reproduce PRIORITY 0 WHEN ENERGY >= 1500
    REPLICATE              ; VM 2u; CellStore charges copy 64u + L*u and reserves daughter mass
    DIVIDE                 ; VM 2u; evolution divides when ReadyToDivide and space exists
END
