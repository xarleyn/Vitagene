; g18_mimic.asm — green-beard cheater / mimic (VIT-158 reference genome)
;
; Carries the same KIN1 family A as g16_family_hunter, so g16's KIN1-based
; NonKinOnly attacks treat it as kin. Its behaviour is purely selfish: it
; chases the nearest live cell (SCAN NEAREST_*) and strikes with selector 0
; (Any), which includes family members, exploiting the trust encoded by the
; shared cassette. It feeds like g16 (PUNCTURE + DIGEST dose 1) and divides
; at the standard energy threshold. This genome is the reference
; demonstrator for VIT-159 green-beard vulnerability.
;
; GENES AND COSTS (u scale, 1u = 256 raw energy, 1q = 65,536 raw matter)
;   Init (PRIORITY 50, runs once):
;     R0 = #1     digest dose 1q
;     R1 = #0     selector raw 0 = (0 << 16) | Any (no kin filter)
;     R2 = 0.25   chase step (Q16.16 world units)
;     R3 = 2.25   strike range (contact reach is ~2.4 wu)
;     SILENCE Init
;   Hunt (PRIORITY 30, WHEN ENERGY < 1800):
;     SCAN NEAREST_DIST (4u); no neighbor -> HALT. Within 2.25 wu ->
;     PUNCTURE R1 (3u VM + 8u action) and DIGEST R1, R0 (3u VM + 4u action).
;     Otherwise SCAN NEAREST_DIR (4u) + MOVE (base + per-unit cost).
;   Split (PRIORITY 10, WHEN ENERGY >= 1300):
;     REPLICATE / DIVIDE with the standard CellStore preconditions/costs.
;
; NONCODING LAYOUT
;   PHN1 (23 bytes) || KIN1 (22 bytes, family A — mimicked from g16)
;   KIN1 = 4B494E31010001A102A103A104A105A106A107A108A1
;   (magic "KIN1", version 1, flags 0, alleles 0xA101..0xA108 little-endian)
NONCODING PHN1 WARM 0.85 COOL 0.15 DARK 0.2 SAT 0.9 WALL 0.5 WAVINESS 0.5 SHAPE Lobed PARAM 6144
NONCODING 4B494E31010001A102A103A104A105A106A107A108A1

GENE Init PRIORITY 50
    LOAD R0, #1
    LOAD R1, #0
    LOAD R2, 0.25
    LOAD R3, 2.25
    SILENCE Init
END

GENE Hunt PRIORITY 30 WHEN ENERGY < 1800
    SCAN NEAREST_DIST -> R4
    CMP R4, 0
    JEQ Rest
    CMP R4, R3
    JLT Strike
    SCAN NEAREST_DIR -> R5
    MOVE R5, R2
    HALT
Strike:
    PUNCTURE R1
    DIGEST R1, R0
    HALT
Rest:
    HALT
END

GENE Split PRIORITY 10 WHEN ENERGY >= 1300
    REPLICATE
    DIVIDE
END
