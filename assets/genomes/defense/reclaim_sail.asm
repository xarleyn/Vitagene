; Reclaim Sail. Same appearance and surface markers as the Ink Sail.
NONCODING PHN1 WARM 0.875 COOL 0.5625 DARK 0.0625 SAT 0.9375 WALL 0.125 WAVINESS 0.5 SHAPE Wavy PARAM 24576
NONCODING 4B494E310100014F024F034F044F054F064F074F084F

GENE SailInit PRIORITY 40
    LOAD R0, #1
    LOAD R1, 0.125
    LOAD R5, #0
    LOAD R2, 0.125
    LOAD R3, 0.5
    LOAD R6, #2
    LOAD R7, 4.875
    LOAD R9, 0.25
    LOAD R10, #4
    SILENCE Release
    SILENCE SailInit
END
GENE Helm PRIORITY 39 WHEN AGE < 4
    SCAN NEAREST_DIR -> R2
    ADD R2, R2, R3
END
; A stranger is a local cue, not proof of predation. Flee now, without
; waiting for the next metabolic pulse. Retire before issuing the sole order.
GENE Watch PRIORITY 38 WHEN NEIGHBORS >= 1 AND ENERGY >= 96
    SCAN NONKIN_NEAREST_DIST -> R8
    CMP R8, R5
    JEQ Wait
    CMP R8, R7
    JGE Wait
    SILENCE Watch
    SYNTHESIZE 5, R0
    REINFORCE R0
    SCAN NONKIN_NEAREST_DIR -> R2
    ADD R2, R2, R9
    MOVE R2, R6
    MOVE R2, R6
    MOVE R2, R6
    MOVE R2, R6
    EXPRESS Release
Wait:
    HALT
END
; Four VM passes including this one span a full metabolic period.
; Recheck the local cue before spending the charge.
GENE Release PRIORITY 37
    DEC R10
    CMP R10, R5
    JNE Later
    SILENCE Release
    SCAN NONKIN_NEAREST_DIST -> R8
    CMP R8, R5
    JEQ Clear
    CMP R8, R7
    JGE Clear
    EMIT TOXINS, R0
    HALT
Clear:
    ; One paid attempt to recover an unused full portion, subject to O2.
    CONVERT R0, 5, 0
Later:
    HALT
END
GENE HoldFast PRIORITY 31 WHEN NEIGHBORS >= 1 AND AGE >= 12
    ATTACH R5
END
GENE Harvest PRIORITY 30 WHEN LIGHT >= 0.1
    CONVERT R0, 0, 1
END
GENE Day PRIORITY 29 WHEN LIGHT >= 0.1 AND AGE >= 7
    MOVE R2, R1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
END
GENE Vent PRIORITY 22 WHEN BIOMASS >= 16 AND ENERGY >= 1320
    CONVERT R0, 1, 0
END
GENE Reserve PRIORITY 20 WHEN LIGHT < 0.1
    CONVERT R0, 1, 0
END
GENE Launch PRIORITY 10 WHEN BIOMASS >= 16 AND ENERGY >= 1350
    REPLICATE
    DIVIDE
END
