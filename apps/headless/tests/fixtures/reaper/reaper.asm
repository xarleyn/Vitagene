; g16_reaper — custom obligate contact predator.
; Pursues the nearest body when hungry; bites at full dose in contact.
; When starving it enters frenzy and attempts a second bite in the same tick.
GENE Init PRIORITY 50
    LOAD R0, #1
    LOAD R1, #0
    LOAD R2, 0.5
    LOAD R3, 2.25
    SILENCE Init
END
GENE Hunt PRIORITY 40 WHEN ENERGY < 1600
    SCAN NEAREST_DIST -> R4
    CMP R4, R1
    JEQ Roam
    CMP R4, R3
    JLT Feed
Roam:
    SCAN NEAREST_DIR -> R5
    MOVE R5, R2
    HALT
Feed:
    DIGEST R1, R0
END
GENE Frenzy PRIORITY 30 WHEN ENERGY < 900 AND NEIGHBORS >= 1
    DIGEST R1, R0
END
GENE Split PRIORITY 20 WHEN ENERGY >= 1250
    REPLICATE
    DIVIDE
END
