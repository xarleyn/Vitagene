; g16_family_hunter.asm — kin-aware family hunter (VIT-158 reference genome)
;
; A contact predator that carries KIN1 family A together with a PHN1
; phenotype cassette. It tracks the nearest non-kin via SCAN NONKIN_*, and
; strikes only candidates selected with the NonKinOnly flag (raw selector 2),
; so kin hiding in the same crowd are skipped even when they are closer.
; SCAN KIN_MAX and SCAN KIN_NEAREST_DIST are read explicitly to confirm that
; kin presence never turns into prey; when no non-kin is in range the cell
; holds position instead of biting.
;
; GENES AND COSTS (u scale, 1u = 256 raw energy, 1q = 65,536 raw matter)
;   Init (PRIORITY 50, runs once):
;     R0 = #1                  digest dose 1q
;     R1 = 0.000030517578125   selector raw 2 = (0 << 16) | NonKinOnly
;     R2 = 0.25               chase step (Q16.16 world units)
;     R3 = 2.25               strike range (contact reach is ~2.4 wu)
;     R10 = 0.5               kin-relatedness threshold mirror (Q16.16 0.5)
;     SILENCE Init            1u activation + 2u load/instruction costs
;   Hunt (PRIORITY 30, WHEN ENERGY < 1800):
;     SCAN KIN_MAX, SCAN KIN_NEAREST_DIST, SCAN NONKIN_NEAREST_DIST —
;     4u each. Near non-kin (< 2.25 wu): PUNCTURE selector R1 (3u VM +
;     8u action) and DIGEST selector R1, dose R0 (3u VM + 4u action at 1q).
;     Otherwise MOVE toward NONKIN_NEAREST_DIR (base + per-unit cost in
;     MechanicsConfig). No non-kin in the surface sensor radius: HALT.
;   Split (PRIORITY 10, WHEN ENERGY >= 1300):
;     REPLICATE (2u VM; CellStore charges 64u + L*u when preconditions hold)
;     DIVIDE (2u VM; 64u when ReadyToDivide).
;
; NONCODING LAYOUT
;   PHN1 (23 bytes) || KIN1 (22 bytes, family A)
;   KIN1 = 4B494E31010001A102A103A104A105A106A107A108A1
;   (magic "KIN1", version 1, flags 0, alleles 0xA101..0xA108 little-endian)
NONCODING PHN1 WARM 0.9 COOL 0.1 DARK 0.25 SAT 0.9 WALL 0.5 WAVINESS 0.5 SHAPE Polygon PARAM 8192
NONCODING 4B494E31010001A102A103A104A105A106A107A108A1

GENE Init PRIORITY 50
    LOAD R0, #1
    LOAD R1, 0.000030517578125
    LOAD R2, 0.25
    LOAD R3, 2.25
    LOAD R10, 0.5
    SILENCE Init
END

GENE Hunt PRIORITY 30 WHEN ENERGY < 1800
    SCAN KIN_MAX -> R4
    SCAN KIN_NEAREST_DIST -> R5
    SCAN NONKIN_NEAREST_DIST -> R6
    CMP R6, 0
    JEQ Hold
    CMP R6, R3
    JLT Strike
    SCAN NONKIN_NEAREST_DIR -> R7
    MOVE R7, R2
    HALT
Strike:
    PUNCTURE R1
    DIGEST R1, R0
    HALT
Hold:
    ; No non-kin in sensor range: inspect KIN_MAX/KIN_NEAREST_DIST and stay
    ; put; family members are never chased or bitten.
    CMP R4, R10
    JLT Stay
    CMP R5, 0
    JEQ Stay
Stay:
    HALT
END

GENE Split PRIORITY 10 WHEN ENERGY >= 1300
    REPLICATE
    DIVIDE
END
