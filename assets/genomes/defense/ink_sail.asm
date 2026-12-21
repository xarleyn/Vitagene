; Ink Sail. A short light pulse can fund one local X release.
; Same surface markers as the other shoal founders. No immunity to attacks.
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
    SILENCE SailInit
END
; Hold structural synthesis for one metabolic pulse. B and M would consume F first.
GENE Prime PRIORITY 38 WHEN AGE < 7 AND LIGHT >= 0.1
    CONVERT R0, 0, 1
    SYNTHESIZE 5, R0
END
; Refuse to spend the reserve on distant or absent strangers.
; The release precedes movement. Retire this gene even when the charge is empty.
GENE Watch PRIORITY 37 WHEN AGE >= 7 AND ENERGY >= 96
    SCAN NONKIN_NEAREST_DIST -> R8
    CMP R8, R5
    JEQ Wait
    CMP R8, R7
    JGE Wait
    EMIT TOXINS, R0
    REINFORCE R0
    SILENCE Watch
    ; Turn one quarter away from the bearing and move across the pursuit.
    SCAN NONKIN_NEAREST_DIR -> R2
    ADD R2, R2, R9
    MOVE R2, R6
    MOVE R2, R6
    MOVE R2, R6
    MOVE R2, R6
Wait:
    HALT
END
GENE Helm PRIORITY 32 WHEN AGE < 4
    SCAN NEAREST_DIR -> R2
    ADD R2, R2, R3
END
GENE HoldFast PRIORITY 31 WHEN NEIGHBORS >= 1 AND AGE >= 12
    ATTACH R5
END
GENE Day PRIORITY 30 WHEN LIGHT >= 0.1 AND AGE >= 7
    MOVE R2, R1
    CONVERT R0, 0, 1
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
