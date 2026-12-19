; Drift across feeding grounds. Take small meals before the reserve runs out.
; Scarcity increases the chance of a fatal encounter naturally.
GENE Init PRIORITY 40
    LOAD R0, #1
    LOAD R1, #0
    LOAD R2, 0.5
    LOAD R3, 0.09375
    SILENCE Init
END
GENE Forage PRIORITY 35 WHEN NEIGHBORS >= 1 AND ENERGY < 1750
    DIGEST R1, R2
END
GENE Sail PRIORITY 30 WHEN LIGHT >= 0.1
    MOVE R2, R3
    CONVERT R0, 0, 1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
END
GENE Burn PRIORITY 20 WHEN BIOMASS >= 16 AND ENERGY >= 2400
    CONVERT R0, 1, 0
END
GENE Split PRIORITY 10 WHEN BIOMASS >= 16 AND ENERGY >= 1300
    REPLICATE
    DIVIDE
END
