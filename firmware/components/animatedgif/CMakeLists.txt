# AnimatedGIF by Larry Bank (BitBank Software), Apache-2.0, vendored unchanged
# (see README.md), with a C interface of OPad's own (gif_player.h)
idf_component_register(SRCS "AnimatedGIF.cpp" "gif_player.cpp"
                       INCLUDE_DIRS "include"
                       PRIV_INCLUDE_DIRS "." "shim"
                       PRIV_REQUIRES heap esp_timer)
# millis() and delay(), which it takes from the Arduino core
target_compile_options(${COMPONENT_LIB} PRIVATE -include gif_arduino.h)
# Its own code, as upstream ships it: warnings that are not ours to fix
target_compile_options(${COMPONENT_LIB} PRIVATE -Wno-unused-variable -Wno-unused-function
                       -Wno-unused-but-set-variable -Wno-maybe-uninitialized -Wno-comment)
