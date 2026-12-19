; A slow spiral prevents descendants from stripping one nutrient patch.
GENE SetCourse PRIORITY 30
    LOAD R0, #1
    LOAD R1, 0.0625
    LOAD R2, 0.00390625
    SILENCE SetCourse
END
GENE Sail PRIORITY 20 WHEN LIGHT >= 0.2
    ADD R3, R3, R2
    MOVE R3, R1
    CONVERT R0, 0, 1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
END
GENE Split PRIORITY 10 WHEN ENERGY >= 1350
    REPLICATE
    DIVIDE
END
