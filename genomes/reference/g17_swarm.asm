; g17_swarm.asm — kin-clustering swarm member (VIT-158/VIT-189 reference genome)
;
; Carries its own KIN1 family S (swarm) so related cells recognize each other
; through the heritable cassette. Growth and swarm behavior share one periodic
; Life gene: Grow runs once per 10 Hz metabolic window (every 3rd VM tick, so
; each metabolism tick receives one CONVERT/SYNTHESIZE set without paying for
; duplicate VM ticks), and Swarm runs every 8th Grow pulse (24 VM ticks / 48
; base ticks). Each Swarm pulse counts kin with SCAN KIN_NEAREST_DIST (0 means
; no kin), closes on the nearest kin (KIN_NEAREST_DIR) when kin are farther
; than 3.0 wu, attaches with the KinOnly selector (raw 1) when within 3.0 wu,
; and broadcasts EMIT channel 0 only when no family signal is currently heard.
; Without kin in the surface sensor radius it never follows or attaches to
; strangers; it drifts in a slow search arc instead.
;
; GENES AND COSTS (u scale, 1u = 256 raw energy, 1q = 65,536 raw matter)
;   Init (PRIORITY 60, runs once):
;     R0 = #1                  quantum / emit strength 1.0
;     R1 = 0.0000152587890625  selector raw 1 = (0 << 16) | KinOnly
;     R2 = 0.5                move step (Q16.16 world units)
;     R3 = 3.0                attach / close range (above grown contact distance)
;     R4 = #0                 shared zero constant (avoids CMP literal expansion)
;     R8 = #0                 dispersion heading accumulator start
;     R10 = 0.001953125       dispersion arc increment (Q16.16 turns)
;     R11 = #0                swarm pulse timer (decremented on Grow pulses)
;     R12 = #0                Grow pulse timer (decremented every VM tick)
;     SILENCE Init
;   Life (PRIORITY 40):
;     DEC/CMP/JGE R12 gates Grow to one pulse per 3 VM ticks (= 10 Hz
;     metabolic window): CONVERT 0 -> 1 (photosynthesis), SYNTHESIZE 2
;     (biomass) and 3 (membrane), reload R12 = 2.
;     On Grow pulses DEC/CMP/JGE R11 gates Swarm to one pulse per 8 Grow
;     pulses (~48 base ticks): SCAN KIN_NEAREST_DIST -> R5; zero -> Disperse
;     (turning MOVE search arc, never chasing non-kin); within 3.0 wu ->
;     Cluster: ATTACH R1 (KinOnly) and, if R6 == 0, EMIT channel 0 strength
;     R0; farther -> SCAN KIN_NEAREST_DIR + MOVE toward kin. Reload R11 = 7.
;   Split (PRIORITY 10, WHEN BIOMASS >= 16 AND ENERGY >= 1500):
;     REPLICATE / DIVIDE with the standard CellStore preconditions/costs.
;
; NONCODING LAYOUT
;   PHN1 (23 bytes) || KIN1 (22 bytes, family S)
;   KIN1 = 4B494E310100015A025A035A045A055A065A075A085A
;   (magic "KIN1", version 1, flags 0, alleles 0x5A01..0x5A08 little-endian)
NONCODING PHN1 WARM 0.15 COOL 0.8 DARK 0.2 SAT 0.85 WALL 0.375 WAVINESS 0.25 SHAPE Wavy PARAM 4096
NONCODING 4B494E310100015A025A035A045A055A065A075A085A

GENE Init PRIORITY 60
    LOAD R0, #1
    LOAD R1, 0.0000152587890625
    LOAD R2, 0.5
    LOAD R3, 3.0
    LOAD R4, #0
    LOAD R8, #0
    LOAD R10, 0.001953125
    LOAD R11, #0
    LOAD R12, #0
    SILENCE Init
END

GENE Life PRIORITY 40
    DEC R12
    CMP R12, R4
    JGE End
    LOAD R12, #2
    CONVERT R0, 0, 1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
    DEC R11
    CMP R11, R4
    JGE End
    SCAN KIN_NEAREST_DIST -> R5
    CMP R5, R4
    JEQ Disperse
    CMP R5, R3
    JLT Cluster
    SCAN KIN_NEAREST_DIR -> R7
    MOVE R7, R2
    LOAD R11, #7
    HALT
Cluster:
    ATTACH R1
    RECEIVE 0 -> R6
    CMP R6, R4
    JNE Quiet
    EMIT 0, R0
Quiet:
    LOAD R11, #7
    HALT
Disperse:
    ADD R8, R8, R10
    MOVE R8, R2
    LOAD R11, #7
End:
    HALT
END

GENE Split PRIORITY 10 WHEN BIOMASS >= 16 AND ENERGY >= 1500
    REPLICATE
    DIVIDE
END
