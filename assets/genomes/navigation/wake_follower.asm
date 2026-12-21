; Wake Follower. A rising pulse and one matching neighbour open the helm.
NONCODING PHN1 WARM 0.25 COOL 0.875 DARK 0.125 SAT 1 WALL 0 WAVINESS 0.5 SHAPE Lobed PARAM 40000
NONCODING 4B494E31010001C102C103C104C105C106C107D108D1

GENE Helm PRIORITY 60
    LOAD R0, #1
    LOAD R1, 0.000030517578125
    LOAD R3, #2
    LOAD R7, #0
    LOAD R8, 0.75
    SILENCE Helm
END

; Drop a faded pulse once, then stay quiet until a fresh one arrives.
GENE Flush PRIORITY 55 WHEN SIGNAL < 0.015625
    LOAD R5, #0
    SILENCE Flush
END

; R5 retains the last sample above the noise floor.
; One relative and exactly six common tags exclude a second follower.
GENE Listen PRIORITY 50 WHEN SIGNAL >= 0.015625
    EXPRESS Flush
    SENSE SIGNAL -> R4
    CMP R5, R4
    ADD R5, R4, R7
    JGE Wait
    SCAN KIN_COUNT -> R4
    CMP R4, R0
    JNE Wait
    SCAN KIN_MAX -> R4
    CMP R4, R8
    JNE Wait
    SCAN KIN_NEAREST_DIST -> R4
    SUB R4, R4, R3
    CMP R7, R4
    JGE Wait
    SCAN KIN_NEAREST_DIR -> R2
    MOVE R2, R4
Wait:
    HALT
END

; NonKinOnly selects among actual contacts without a second distance scan.
GENE Share PRIORITY 40 WHEN NEIGHBORS >= 1
    DIGEST R1, R0
END

GENE Day PRIORITY 30 WHEN LIGHT >= 0.1
    CONVERT R0, 0, 1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
END
GENE Reserve PRIORITY 20 WHEN LIGHT < 0.1 OR ENERGY >= 1250
    CONVERT R0, 1, 0
END
GENE Bud PRIORITY 10 WHEN BIOMASS >= 16 AND ENERGY >= 1350
    REPLICATE
    DIVIDE
END
