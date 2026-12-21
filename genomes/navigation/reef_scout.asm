; Reef scout. Swim east at birth. A blocked axis sends the next stroke
; away from the contact, and the course persists in R2 until the next hit.
NONCODING PHN1 WARM 0.25 COOL 0.875 DARK 0.125 SAT 1 WALL 0 WAVINESS 0.25 SHAPE Rod PARAM 47000

GENE Compass PRIORITY 60
    LOAD R0, #1
    LOAD R2, #0
    LOAD R7, #0
    ; Each pair selects the same direction on a wall or a reef.
    LOAD R3, #17
    LOAD R4, #34
    LOAD R5, #68
    SILENCE Compass
END

GENE Helm PRIORITY 50
    RECEIVE 15 -> R8
    CMP R8, R7
    JEQ Swim
    AND R9, R8, R3
    CMP R9, R7
    JNE West
    AND R9, R8, R4
    CMP R9, R7
    JNE South
    AND R9, R8, R5
    CMP R9, R7
    JNE East
    LOAD R2, 0.25
    JMP Swim
West:
    LOAD R2, 0.5
    JMP Swim
South:
    LOAD R2, 0.75
    JMP Swim
East:
    LOAD R2, #0
Swim:
    MOVE R2, R0
END

GENE Day PRIORITY 40 WHEN LIGHT >= 0.1
    CONVERT R0, 0, 1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
END
GENE Reserve PRIORITY 45 WHEN LIGHT < 0.1 OR ENERGY < 350
    CONVERT R0, 1, 0
END
GENE Bud PRIORITY 20 WHEN BIOMASS >= 16 AND ENERGY >= 1350
    REPLICATE
    DIVIDE
END
