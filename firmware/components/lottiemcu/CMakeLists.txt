# LottieMCU 1.1.0 by Jobit Joseph, MIT, vendored unchanged (see README.md),
# with a C interface of OPad's own (lottie_player.h)
idf_component_register(SRCS "LottieMCU.cpp" "lottie_player.cpp"
                       INCLUDE_DIRS "include"
                       PRIV_INCLUDE_DIRS "." "shim"
                       PRIV_REQUIRES heap)
# Its PSRAM-aware allocation is behind the Arduino core's define
target_compile_definitions(${COMPONENT_LIB} PRIVATE ARDUINO_ARCH_ESP32)
