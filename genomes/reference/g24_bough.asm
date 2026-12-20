; Bough. Pay for a wall and link to as-yet unbound relatives.
; Raw selector 1 = nearest kin. New tips can form branches at any bearing.
NONCODING PHN1 WARM 0.25 COOL 0.9375 DARK 0.125 SAT 1 WALL 0.25 WAVINESS 0.5 SHAPE Wavy PARAM 32768
NONCODING 4B494E310100014F024F034F044F054F064F074F084F

GENE Wake PRIORITY 50
    LOAD R0, #1
    LOAD R1, 0.0000152587890625
    SILENCE Wake
END
GENE Join PRIORITY 40 WHEN NEIGHBORS >= 1 AND AGE < 180
    ATTACH R1
END
GENE Mend PRIORITY 35 WHEN DAMAGE > 0
    REPAIR R0
END
GENE Bud PRIORITY 30 WHEN LIGHT >= 0.1
    CONVERT R0, 0, 1
    SYNTHESIZE 2, R0
    SYNTHESIZE 3, R0
END
; Hold fuel for the night. The interpolated oxygen sensor is a local hint,
; not a reservation. The reaction still checks the exact field cell.
GENE Dusk PRIORITY 20 WHEN LIGHT < 0.1 AND OXYGEN >= 1
    CONVERT R0, 1, 0
END
GENE Branch PRIORITY 10 WHEN BIOMASS >= 16 AND ENERGY >= 1550
    REPLICATE
    DIVIDE
END
