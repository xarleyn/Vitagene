; Pathfinder. Save a bearing only after a measured gain in biomass.
; The tag shares six of eight loci with the Wake Follower.
NONCODING PHN1 WARM 0.875 COOL 0.25 DARK 0.125 SAT 1 WALL 0 WAVINESS 0.25 SHAPE Rod PARAM 49000
NONCODING 4B494E31010001C102C103C104C105C106C107C108C1

GENE Compass PRIORITY 60
    LOAD R0, #1
    LOAD R1, 0.000030517578125
    LOAD R3, 1.5
    LOAD R4, 0.0625
    LOAD R6, #2
    LOAD R7, #0
    LOAD R14, 550
    SILENCE Receipt
    SILENCE Compass
END

; The attempt was issued on the previous VM tick. Encode due east as 1,
; leaving zero for an empty memory. A hungry finder keeps the route private.
GENE Receipt PRIORITY 50
    SILENCE Receipt
    SENSE BIOMASS -> R9
    CMP R8, R9
    JGE Quiet
    INC R10, R2
    STORE R10, [R7 + 0]
    SENSE ENERGY -> R13
    CMP R13, R14
    JLT Quiet
    EMIT SIGNAL, R0
Quiet:
    HALT
END

; Light supplies fuel and membrane. Only a meal adds biomass here.
GENE Sail PRIORITY 45 WHEN LIGHT >= 0.1
    CONVERT R0, 0, 1
    SYNTHESIZE 3, R0
END
GENE Reserve PRIORITY 40 WHEN LIGHT < 0.1 OR ENERGY >= 1250
    CONVERT R0, 1, 0
END
GENE Brood PRIORITY 35 WHEN BIOMASS >= 16 AND ENERGY >= 1350
    REPLICATE
    DIVIDE
END

; R1 is the raw NonKinOnly selector. R2 holds the most recent attempt,
; not the course to resume. Keep exploratory turns separate in R11.
GENE Seek PRIORITY 30
    SCAN NONKIN_NEAREST_DIST -> R5
    CMP R5, R7
    JEQ Lost
    SCAN NONKIN_NEAREST_DIR -> R2
    CMP R3, R5
    JGE Feed
    SUB R10, R5, R3
    MOVE R2, R10
    CMP R6, R10
    JLT Done
Feed:
    SENSE BIOMASS -> R8
    DIGEST R1, R0
    EXPRESS Receipt
    HALT
Lost:
    LOAD R2, [R7 + 0]
    CMP R2, R7
    JEQ Sweep
    DEC R2
    MOVE R2, R6
    HALT
Sweep:
    ADD R11, R11, R4
    MOVE R11, R6
Done:
    HALT
END
