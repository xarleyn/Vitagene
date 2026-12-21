; Obligate contact feeder. No light capture or synthesis.
; Disperse briefly after birth, then close on the nearest local body.
NONCODING PHN1 WARM 0.6875 COOL 0.0625 DARK 0.625 SAT 1 WALL 0.4375 WAVINESS 0 SHAPE Rod PARAM 32768
GENE Init PRIORITY 50
    LOAD R0, #1
    LOAD R1, #0
    LOAD R2, 0.375
    LOAD R3, 2.25
    LOAD R4, 0.5
    SILENCE Init
END
GENE Scatter PRIORITY 40 WHEN AGE < 10
    SCAN NEAREST_DIR -> R5
    ADD R5, R5, R4
    MOVE R5, R2
END
GENE Track PRIORITY 30 WHEN AGE >= 10 AND ENERGY < 1650
    SCAN NEAREST_DIST -> R6
    CMP R6, R1
    JEQ Roam
    CMP R6, R3
    JLT Eat
    SCAN NEAREST_DIR -> R5
Roam:
    MOVE R5, R2
    HALT
Eat:
    DIGEST R1, R0
END
GENE Split PRIORITY 20 WHEN ENERGY >= 1300
    REPLICATE
    DIVIDE
END
