; Grazer. A small bite with no puncture, followed by a rest when fed.
; Any neighbour is eligible. R1 is the nearest slot, R2 is 3/8 dose.
; No light input, automatic targeting by species or free food.
NONCODING PHN1 WARM 1 COOL 0.125 DARK 0.4375 SAT 1 WALL 0 WAVINESS 0 SHAPE Rod PARAM 49152

GENE Wake PRIORITY 50
    LOAD R0, #1
    LOAD R1, #0
    LOAD R2, 0.375
    LOAD R3, 1.75
    LOAD R4, 0.03125
    SILENCE Breathe
    SILENCE Nibble
    SILENCE Wake
END
; Start foraging once the founding reserve runs low.
GENE Hunger PRIORITY 45 WHEN ENERGY < 380
    EXPRESS Breathe
    EXPRESS Nibble
    SILENCE Hunger
END
; A meal can contain fractions of fuel. Breathe once there is a full quantum.
GENE Breathe PRIORITY 40 WHEN OXYGEN >= 1
    CONVERT R0, 1, 0
END
GENE Nibble PRIORITY 30 WHEN ENERGY < 1750
    SCAN NEAREST_DIST -> R5
    CMP R5, R1
    JEQ Search
    CMP R3, R5
    JGE Eat
    SCAN NEAREST_DIR -> R6
    SUB R7, R5, R3
    MOVE R6, R7
Eat:
    DIGEST R1, R2
    HALT
Search:
    ADD R6, R6, R4
    MOVE R6, R0
END
GENE Split PRIORITY 10 WHEN BIOMASS >= 16 AND ENERGY >= 1350
    REPLICATE
    DIVIDE
END
