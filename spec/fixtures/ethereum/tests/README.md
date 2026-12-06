# Vendored fixtures

`RLPTests/rlptest.json` comes from the upstream
[ethereum/tests](https://github.com/ethereum/tests) repository (MIT licensed,
same Common RLP test suite as in eth.rb's spec suite at reference version
0.5.18). It is vendored here so differential testing does not depend on the
eth gem's layout.

`ABITests/basic_abi_tests.json` likewise comes from upstream
[ethereum/tests](https://github.com/ethereum/tests) (MIT), vendored from the
eth.rb 0.5.18 spec suite for offline differential testing.
