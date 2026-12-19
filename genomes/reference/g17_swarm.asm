; g17_swarm.asm — kin-clustering swarm member (VIT-158 reference genome)
;
; Carries its own KIN1 family S (swarm) so related cells recognize each other
; through the heritable cassette. Every VM tick it receives the family signal
; channel, counts kin with SCAN KIN_COUNT, closes on the nearest kin
; (KIN_NEAREST_DIR) when kin are farther than 2.0 wu, attaches with the
; KinOnly selector (raw 1) when within 2.0 wu, and broadcasts EMIT channel 0
; when no family signal is currently heard. Without kin in the surface sensor
; radius it never follows or attaches to strangers; it drifts in a slow
; search arc instead.
;
; GENES AND COSTS (u scale, 1u = 256 raw energy, 1q = 65,536 raw matter)
;   Init (PRIORITY 50, runs once):
;     R0 = #1                  quantum / emit strength 1.0
;     R1 = 0.0000152587890625  selector raw 1 = (0 << 16) | KinOnly
;     R2 = 0.25               move step (Q16.16 world units)
;     R3 = 2.0                attach / close range (within contact reach)
;     R8 = #0                 dispersion heading accumulator start
;     R10 = 0.001953125       dispersion arc increment (Q16.16 turns)
;     SILENCE Init
;   Swarm (PRIORITY 40):
;     RECEIVE 0 -> R6         family signal listener (1u + 1u)
;     SCAN KIN_COUNT          kin count (4u); zero -> Disperse
;     SCAN KIN_NEAREST_DIST   distance to nearest kin (4u)
;     within 2.0 wu -> Cluster: ATTACH R1 (3u VM + attach cost) and, if
;       no signal was heard (R6 == 0), EMIT channel 0 strength R0 (3u VM +
;       emit base/per-strength cost in MechanicsConfig)
;     farther -> SCAN KIN_NEAREST_DIR (4u) + MOVE toward kin (base + per-unit)
;     Disperse: turning MOVE search arc, never chasing non-kin.
;   Grow (PRIORITY 20, WHEN LIGHT >= 0.1): photosynthesis CONVERT 0 -> 1 and
;     SYNTHESIZE biomass (2) and membrane (3), as in g0_phototroph.
;   Split (PRIORITY 10, WHEN BIOMASS >= 16 AND ENERGY >= 1300):
;     REPLICATE / DIVIDE with the standard CellStore preconditions/costs.
;
; NONCODING LAYOUT
;   PHN1 (23 bytes) || KIN1 (22 bytes, family S)
;   KIN1 = 4B494E310100015A025A035A045A055A065A075A085A
;   (magic "KIN1", version 1, flags 0, alleles 0x5A01..0x5A08 little-endian)
NONCODING PHN1 WARM 0.15 COOL 0.8 DARK 0.2 SAT 0.85 WALL 0.375 WAVINESS 0.25 SHAPE Wavy PARAM 4096
NONCODING 4B494E310100015A025A035A045A055A065A075A085A

GENE Init PRIORITY 50
    LOAD R0, #1
    LOAD R1, 0.0000152587890625
    LOAD R2, 0.25
    LOAD R3, 2.0
    LOAD R8, #0
    LOAD R10, 0.001953125
    SILENCE Init
END

GENE Swarm PRIORITY 40
    RECEIVE 0 -> R6
    SCAN KIN_COUNT -> R4
    CMP R4, 0
    JEQ Disperse
    SCAN KIN_NEAREST_DIST -> R5
    CMP R5, R3
    JLT Cluster
    SCAN KIN_NEAREST_DIR -> R7
    MOVE R7, R2
    HALT
Cluster:
    ATTACH R1
    CMP R6, 0
    JNE Quiet
    EMIT 0, R0
Quiet:
    HALT
Disperse:
    ADD R8, R8, R10
    MOVE R8, R2
    HALT
END

GENE Grow PRIORITY 20 WHEN LIGHT >= 0.1
    CONVERT R0, 0, 1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
END

GENE Split PRIORITY 10 WHEN BIOMASS >= 16 AND ENERGY >= 1300
    REPLICATE
    DIVIDE
END
