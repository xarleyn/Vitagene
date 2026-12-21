; Circulating tissue, ruleset 11. R6 opens the local valves.
; R7/R8/R9 are energy, membrane and biomass set points, updated each pulse.
NONCODING PHN1 WARM 0.125 COOL 0.875 DARK 0.125 SAT 1 WALL 0.25 WAVINESS 0.25 SHAPE Polygon PARAM 40960
NONCODING 4B494E31010001C602C603C604C605C606C607C608C6

GENE Wake PRIORITY 80
    LOAD R0, #1
    LOAD R1, 0.0000152587890625
    LOAD R2, 0.000030517578125
    LOAD R4, #3
    LOAD R6, 0.000091552734375
    LOAD R7, #850
    LOAD R8, #3
    LOAD R9, #7
    LOAD R10, #0
    LOAD R12, #13
    LOAD R13, 1.875
    LOAD R14, #15
    LOAD R15, 0.25
    SILENCE Guard
    SILENCE Cinch
    SILENCE Wake
END
; Only direct impact can initiate a broadcast. Listeners do not echo it.
GENE Alarm PRIORITY 65
    RECEIVE 15 -> R11
    CMP R11, R10
    JEQ Quiet
    EMIT 0, R0
    REINFORCE R0
Quiet:
    HALT
END
GENE Brace PRIORITY 64 WHEN SIGNAL >= 0.25 AND ENERGY >= 750
    REINFORCE R15
END
GENE Mend PRIORITY 63 WHEN DAMAGE > 0
    REPAIR R0
END
; Bank a small initial reserve, including in the generation after regrowth.
GENE Coat PRIORITY 62 WHEN AGE < 6
    REINFORCE R15
END
GENE Breathe PRIORITY 60 WHEN LIGHT < 0.1 OR ENERGY < 1700
    CONVERT R0, 1, 0
END
GENE Fallback PRIORITY 58 WHEN LIGHT >= 0.1 AND ENERGY < 1850
    CONVERT R0, 0, 1
END
GENE Recycle PRIORITY 58 WHEN WASTE >= 1
    CONVERT R0, 4, 0
END
GENE Guard PRIORITY 58 WHEN AGE >= 48
    SILENCE Guard
    DIGEST R2, R0
    PUNCTURE R2
END
GENE Night PRIORITY 57 WHEN LIGHT < 0.1
    RECEIVE 10 -> R3
    CMP R3, R10
    JEQ Dark
    TRANSFER R7, R6, 6
    TRANSFER R0, R6, 1
Dark:
    HALT
END
; Move the wound lip one small step, leaving room for a daughter.
GENE Cinch PRIORITY 56 WHEN ENERGY >= 600
    SILENCE Cinch
    RECEIVE 13 -> R11
    CMP R11, R13
    JLT Still
    CMP R11, R4
    JGE Still
    RECEIVE 14 -> R11
    LOAD R5, 0.03125
    MOVE R11, R5
Still:
    HALT
END
; Synchronize young and old cells with local metabolism.
GENE Pulse PRIORITY 57 WHEN LIGHT >= 0.1
    RECEIVE 10 -> R3
    CMP R3, R10
    JEQ Whole
    ATTACH R1
    TRANSFER R7, R6, 6
    TRANSFER R0, R6, 1
    TRANSFER R9, R6, 2
    TRANSFER R8, R6, 3
    SCAN EMPTY -> R11
    CMP R11, R10
    JEQ Healthy
    LOAD R7, #1750
    LOAD R8, #8
    LOAD R9, #16
    EXPRESS Cinch
    CONVERT R0, 0, 1
    SYNTHESIZE 3, R0
    SYNTHESIZE 2, R0
    REPLICATE
    DIVIDE
Whole:
    HALT
Healthy:
    CMP R8, R4
    JEQ Check
    LOAD R7, #850
    LOAD R8, #3
    LOAD R9, #7
Check:
    RECEIVE 12 -> R11
    CMP R11, R10
    JEQ Routine
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
    HALT
Routine:
    SCAN KIN_COUNT -> R5
    CMP R5, R12
    JLT Gather
    CMP R5, R14
    JGE Sun
    EXPRESS Guard
    HALT
Sun:
    CONVERT R0, 0, 1
    HALT
Gather:
    ABSORB 4, R4
    TRANSFER R0, R1, 4
    TRANSFER R4, R1, 0
    HALT
END
GENE Renew PRIORITY 9 WHEN AGE >= 900 OR NEIGHBORS < 2
    CMP R3, R10
    JEQ Dormant
    CONVERT R0, 0, 1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
Dormant:
    HALT
END
GENE Bud PRIORITY 8 WHEN BIOMASS >= 16 AND AGE >= 900
    REPLICATE
    DIVIDE
END
GENE Sprout PRIORITY 7 WHEN BIOMASS >= 16 AND NEIGHBORS < 2
    REPLICATE
    DIVIDE
END
