; Blue Needle. Obligate contact feeder for the Lagoon.
; Family A shelters G16 and its G18 mimic. No light or field intake.
NONCODING PHN1 WARM 0 COOL 1 DARK 0.0625 SAT 1 WALL 0 WAVINESS 0 SHAPE Rod PARAM 65535
NONCODING 4B494E31010001A102A103A104A105A106A107A108A1

; Start asleep. A hungry founder can wake later in this very VM tick.
GENE WakeKeel PRIORITY 60
    LOAD R0, #1
    LOAD R1, 0.000030517578125
    LOAD R2, #2
    LOAD R3, 1.5
    LOAD R4, 0.015625
    LOAD R7, #0
    SILENCE Rake
    SILENCE Moor
    SILENCE Brood
    SILENCE Hatch
    SILENCE WakeKeel
END

; Remember the hunting state even after the first meal.
GENE Hunger PRIORITY 50 WHEN ENERGY < 448
    EXPRESS Rake
    EXPRESS Moor
    EXPRESS Brood
    SILENCE Hunger
END

; Runs before Brood, starting on the NEXT VM tick.
; Four VM intervals cover 37..48 instructions at 12 per interval.
GENE Hatch PRIORITY 45
    DEC R8
    CMP R8, R7
    JNE Waiting
    DIVIDE
    SILENCE Hatch
Waiting:
    HALT
END

; One copy request per feast. The world also checks membrane reserves.
GENE Brood PRIORITY 40 WHEN ENERGY >= 2816 AND BIOMASS >= 16
    REPLICATE
    LOAD R8, #4
    EXPRESS Hatch
END

; Switch off before Rake. Rest through division and until hunger returns.
GENE Moor PRIORITY 35 WHEN ENERGY >= 2816
    SILENCE Rake
    SILENCE Brood
    EXPRESS Hunger
    SILENCE Moor
END

; Close the gap in one capped stride. Both bites use NonKinOnly.
; With no bearing, continue in a slow arc from the last pursuit.
GENE Rake PRIORITY 30
    SCAN NONKIN_NEAREST_DIST -> R5
    CMP R5, R7
    JEQ Sweep
    CMP R3, R5
    JGE Feed
    SCAN NONKIN_NEAREST_DIR -> R6
    SUB R9, R5, R3
    MOVE R6, R9
Feed:
    DIGEST R1, R0
    DIGEST R1, R0
    HALT
Sweep:
    ADD R6, R6, R4
    MOVE R6, R2
END

GENE PatchHide PRIORITY 10 WHEN DAMAGE > 0
    REPAIR R0
END
