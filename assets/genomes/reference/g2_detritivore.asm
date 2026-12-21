; g2_detritivore.asm — detritivore economic fixture (Genesis G2)
;
; ISA: v1 (45 opcodes), VGEN format 1, 4 instructions total, 2 genes.
;
; This is an economic fixture and control genome, NOT an autonomous
; reproducing starter: it digests local detritus for energy but never
; synthesizes structure (B/M) or divides, so it only persists while detritus
; (or its initial energy) lasts.
;
; LOCAL DETRITUS CHANNEL
;   4 = D (detritus) in the scheduler metabolism namespace (0=N, 1=F, 2=B,
;   3=M, 4=D, 5=X). The scheduler exposes its local organic detritus grid via
;   WorldEnv (ResourceKind::Detritus):
;     * ABSORB 4, R0   transfers up to 1q D from the local detritus grid into
;                      the cell's D pool (capacity 16q);
;     * CONVERT R0, 4, 0 executes reaction 2 (digestion): consumes 1q D
;                      from the cell pool first, then local detritus, deposits
;                      1q N into the local Nutrients field, gains +40u free
;                      energy and releases 8u heat (matter/energy closed).
;   The scheduler resolves ABSORB before reactions in the same 10 Hz window,
;   so absorbed D is available to digestion immediately.
;
; GENES AND COSTS (1u = 256 raw; VM tick = 30 Hz)
;   Init (PRIORITY 20, once per cell):
;     LOAD R0, #1       2u  Q16.16 1.0 = 1q
;     SILENCE Init      2u
;     Activation 1u -> 5u once.
;
;   Digest (PRIORITY 10, always active):
;     ABSORB 4, R0      2u  absorb up to 1q D from local detritus
;     CONVERT R0, 4, 0  2u  digestion D -> N (+40u energy, 8u heat)
;     Activation 1u -> 5u per VM tick = 15u per 10 Hz metabolic window
;     (3 VM ticks), plus 6u basal maintenance per window = 21u.
;   With local detritus: +40u - 21u = +19u net per 6 base ticks while D lasts.
;   Without detritus: ABSORB/CONVERT are rejected atomically (no metabolic
;   cost or energy gain), so the cell loses 21u per 6 base ticks and dies of
;   MaintenanceUnpaid in roughly 145-150 ticks from the 512u starting energy.
;
; See README.md for the scheduler test evidence (with vs without detritus).

; PHN1 phenotype cassette (VIT-85): warm wavy. Visual demonstration only:
; noncoding bytes are never executed by GeneVM and do not change behaviour in
; the cosmetic-only phenotype contract (VIT-82/85).
NONCODING PHN1 WARM 0.75 COOL 0.25 DARK 0.25 SAT 0.875 WALL 0.125 WAVINESS 0.5 SHAPE Wavy PARAM 16384

GENE Init PRIORITY 20
    LOAD R0, #1            ; Q16.16 1.0: one quantum (1q) amount
    SILENCE Init           ; run once per cell; R0 persists across VM ticks
END

GENE Digest PRIORITY 10
    ABSORB 4, R0           ; absorb up to 1q D from the local detritus grid
    CONVERT R0, 4, 0       ; reaction 2 (digestion): 1q D -> 1q N, +40u energy
END
