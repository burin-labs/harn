- Float literals accept an exponent: `1e21`, `1.5e-7`, `2E+3`. `harn fmt`
  writes one for values of at least `1e21` or below `1e-6`, so
  `0.000000001` becomes `1e-9`.
