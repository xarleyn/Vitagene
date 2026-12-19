; Dormant at night. Wait for actual structure before paying for copying.
GENE Wake PRIORITY 30
    LOAD R0, #1
    SILENCE Wake
END
GENE Grow PRIORITY 20 WHEN LIGHT >= 0.1
    CONVERT R0, 0, 1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
END
GENE Split PRIORITY 10 WHEN BIOMASS >= 16 AND ENERGY >= 1300
    REPLICATE
    DIVIDE
END
