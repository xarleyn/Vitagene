; Tissue repair through local traction and relayed supplies, ruleset 9.
; R1/R2 select kin/strangers, R8 rotates transfers. No absolute heading.
NONCODING PHN1 WARM 0.125 COOL 0.875 DARK 0.125 SAT 1 WALL 0.25 WAVINESS 0.375 SHAPE Polygon PARAM 32768
NONCODING 4B494E31010001C602C603C604C605C606C607C608C6

GENE Wake PRIORITY 80
    LOAD R0, #1
    LOAD R1, 0.0000152587890625
    LOAD R2, 0.000030517578125
    LOAD R4, #3
    LOAD R6, #15
    LOAD R7, #21
    LOAD R9, #13
    LOAD R10, #0
    LOAD R12, #1250
    LOAD R13, 1.875
    LOAD R14, #2
    LOAD R15, 0.25
    SILENCE Cinch
    SILENCE Supply
    SILENCE Wake
END
GENE Weave PRIORITY 70 WHEN NEIGHBORS >= 1 AND LIGHT >= 0.1
    ATTACH R1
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
GENE Breathe PRIORITY 60 WHEN LIGHT < 0.1 OR ENERGY < 1200
    CONVERT R0, 1, 0
END
GENE Charge PRIORITY 59 WHEN BIOMASS >= 16 AND ENERGY < 1950
    CONVERT R0, 1, 0
END
GENE Fallback PRIORITY 58 WHEN LIGHT >= 0.1 AND ENERGY < 1850
    CONVERT R0, 0, 1
END
GENE Recycle PRIORITY 58 WHEN WASTE >= 1
    CONVERT R0, 4, 0
END
GENE Night PRIORITY 57 WHEN LIGHT < 0.1 AND NEIGHBORS >= 6
    TRANSFER R0, R8, 1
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
; A positive demand comes from one or two links away.
; Send in paid steps while keeping a structural reserve.
GENE Supply PRIORITY 56 WHEN LIGHT >= 0.1 AND ENERGY >= 600
    SILENCE Supply
    SENSE BIOMASS -> R11
    LOAD R5, #8
    CMP R11, R5
    JLT MakeB
    LOAD R5, 0.0000762939453125
    TRANSFER R0, R5, 2
    JMP Membrane
MakeB:
    SYNTHESIZE 2, R0
Membrane:
    RECEIVE 11 -> R11
    LOAD R5, 3.75
    CMP R11, R5
    JLT MakeM
    LOAD R5, 0.0000762939453125
    TRANSFER R0, R5, 3
    JMP Finish
MakeM:
    SYNTHESIZE 3, R0
Finish:
    HALT
END
GENE Regrow PRIORITY 57 WHEN LIGHT >= 0.1
    INC R3, R3
    CMP R3, R4
    JLT Whole
    LOAD R3, #0
    SCAN EMPTY -> R11
    CMP R11, R10
    JEQ Healthy
    EXPRESS Cinch
    CONVERT R0, 0, 1
    SYNTHESIZE 3, R0
    SYNTHESIZE 2, R0
    REPLICATE
    DIVIDE
Whole:
    HALT
Healthy:
    RECEIVE 12 -> R11
    CMP R11, R10
    JEQ Routine
    EXPRESS Supply
    HALT
Routine:
    INC R8, R8
    AND R8, R8, R4
    OR R8, R8, R1
    SCAN KIN_COUNT -> R5
    CMP R5, R6
    JLT Rim
    CONVERT R0, 0, 1
    CMP R5, R7
    JLT Send
    SENSE ENERGY -> R11
    CMP R11, R12
    JLT Send
    SENSE LIGHT -> R11
    CMP R11, R10
    JNE Rest
Send:
    TRANSFER R14, R8, 1
    HALT
Rim:
    TRANSFER R4, R8, 0
    CMP R5, R9
    JLT Gather
    SENSE AGE -> R11
    LOAD R5, #48
    CMP R11, R5
    JLT Rest
    DIGEST R2, R0
    PUNCTURE R2
    HALT
Gather:
    ABSORB 4, R4
    TRANSFER R0, R8, 4
Rest:
    HALT
END
GENE Renew PRIORITY 9 WHEN AGE >= 1500 OR NEIGHBORS < 2
    CONVERT R0, 0, 1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
END
GENE Bud PRIORITY 8 WHEN BIOMASS >= 16 AND AGE >= 1500
    REPLICATE
    DIVIDE
END
GENE Sprout PRIORITY 7 WHEN BIOMASS >= 16 AND NEIGHBORS < 2
    REPLICATE
    DIVIDE
END
