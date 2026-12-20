; Meadow. An unarmoured mat with a short growth programme.
; A surviving graze reopens room for structural synthesis, so the next
; light pulses replace lost tissue before surplus fuel can accumulate.
NONCODING PHN1 WARM 0.6875 COOL 0.125 DARK 0 SAT 1 WALL 0 WAVINESS 0.125 SHAPE Lobed PARAM 12288

GENE Wake PRIORITY 40
    LOAD R0, #1
    SILENCE Wake
END
GENE Weave PRIORITY 30 WHEN LIGHT >= 0.1
    CONVERT R0, 0, 1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
END
GENE Mend PRIORITY 25 WHEN DAMAGE > 0
    REPAIR R0
END
; A crowded cell can spend surplus fuel rather than blocking its next harvest.
GENE Breathe PRIORITY 20 WHEN LIGHT < 0.1 OR ENERGY >= 2400
    CONVERT R0, 1, 0
END
GENE Spread PRIORITY 10 WHEN BIOMASS >= 16 AND ENERGY >= 1350
    REPLICATE
    DIVIDE
END
