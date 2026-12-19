; g1_dark_response.asm — light-gated phototroph (Genesis G1 reference genome)
;
; ISA: v1 (45 opcodes), VGEN format 1, 12 instructions total, 3 genes.
;
; Conditional response to low light:
;   * The Metabolize gene promoter requires LIGHT >= 0.05 as a cheap
;     transcriptional gate: in total darkness no gene is activated and the
;     cell pays only basal maintenance (1u per base tick).
;   * Inside Metabolize, SENSE LIGHT + CMP + JGE implement the main threshold
;     LIGHT >= 0.25 (Q16.16 raw 16384). Below 0.25 the gene executes HALT
;     early (idle, no costly CONVERT/SYNTHESIZE intents).
;   * Reproduce is also light-gated (LIGHT >= 0.25) and energy-gated
;     (ENERGY >= 1500), so darkness stops both metabolism and division.
;
; METABOLIC CHANNEL IDS
;   0 = N (nutrients)   1 = F (organic fuel)   2 = B (biomass)
;   3 = M (membrane)    4 = D (detritus)       5 = X (toxin)
;   As in G0, numeric ids are used for F/B/M because ISA Channel names do not
;   match the scheduler's metabolism namespace (Biomass is 2 here, not 6).
;   SENSE LIGHT uses the scheduler SenseInputs channel map (LIGHT = channel 2,
;   raw Q16.16 0..=65536), the same channel checked by the promoters.
;
; GENES AND COSTS (1u = 256 raw, 1E = 65,536 raw; VM tick = 30 Hz)
;   Init (PRIORITY 20, runs once per cell; 1u activation + 2u + 2u + 2u):
;     LOAD R0, #1       2u  Q16.16 1.0 = one quantum (1q)
;     LOAD R4, 0.25     2u  Q16.16 0.25 light threshold (constant pool)
;     SILENCE Init      2u  clear own epigenome mask bit; never runs again
;     Registers persist across VM ticks and are not inherited by daughters.
;
;   Metabolize (PRIORITY 10, promoter LIGHT >= 0.05):
;     bright path: 1u activation + SENSE 2u + CMP 1u + JGE 1u
;                  + CONVERT 2u + SYNTHESIZE 2u + SYNTHESIZE 2u = 11u/VM tick
;     dim path   : 1u activation + SENSE 2u + CMP 1u + JGE 1u + HALT 1u
;                  = 6u/VM tick (no reaction intents emitted)
;     dark path  : promoter false -> 0u VM cost (no gene activation)
;     At >= 0.25 light the three reactions match G0: photosynthesis 1q N +
;     1 light accumulator -> 1q F (+96u), biomass synthesis 1q F -> 1q B,
;     membrane synthesis 1q F -> 1q M; the scheduler deduplicates the three
;     VM ticks in each 10 Hz metabolic window and executes 0 -> 3 -> 4.
;
;   Reproduce (PRIORITY 0, promoter ENERGY >= 1500 AND LIGHT >= 0.25):
;     REPLICATE 2u + DIVIDE 2u = activation 1u + 4u = 5u/VM tick while active.
;     The scheduler validates REPLICATE against CellStore preconditions
;     (energy >= 1536u, B >= 16q, M >= 8q) and DIVIDE when ReadyToDivide.
;
; In full light the extra sensing instructions cost 4u per VM tick relative to
; G0 (11u vs 7u), so G1 still grows and divides under light but with a lower
; net energy margin. In darkness G1 stops all VM activity after Init and
; survives on its initial energy far longer than G0. See README.md for the
; measured scheduler test evidence.

; PHN1 phenotype cassette (VIT-85): dark blue with a thin Rod wall. Visual
; demonstration only: noncoding bytes are never executed by GeneVM and do not
; change behaviour in the cosmetic-only phenotype contract (VIT-82/85).
NONCODING PHN1 WARM 0 COOL 0.625 DARK 0.5 SAT 0.875 WALL 0.0625 WAVINESS 0 SHAPE Rod PARAM 32768

GENE Init PRIORITY 20
    LOAD R0, #1            ; Q16.16 1.0: one quantum (1q) reaction amount
    LOAD R4, 0.25          ; Q16.16 0.25: active metabolism light threshold
    SILENCE Init           ; run once per cell; R0/R4 persist across VM ticks
END

GENE Metabolize PRIORITY 10 WHEN LIGHT >= 0.05
    SENSE LIGHT -> R1      ; Q16.16 raw local light (0..=65536)
    CMP R1, R4             ; flags for LIGHT vs 0.25
    JGE MetabolizeActive   ; sufficient light: run metabolism
    HALT                   ; dim light (0.05..0.25): idle, emit no reactions
MetabolizeActive:
    CONVERT R0, 0, 1       ; reaction 0: 1q N -> 1q F (photosynthesis)
    SYNTHESIZE 2, R0       ; reaction 3: 1q F -> 1q B (biomass)
    SYNTHESIZE 3, R0       ; reaction 4: 1q F -> 1q M (membrane)
END

GENE Reproduce PRIORITY 0 WHEN ENERGY >= 1500 AND LIGHT >= 0.25
    REPLICATE              ; VM 2u; CellStore charges copy 64u + L*u
    DIVIDE                 ; VM 2u; evolution divides when ReadyToDivide
END
