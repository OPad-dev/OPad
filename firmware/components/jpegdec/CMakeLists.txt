# JPEGDEC 1.6.2 by Larry Bank (BitBank Software), Apache-2.0, vendored from
# the component registry's bitbank2/jpegdec with one change, see README.md
idf_component_register(SRCS "JPEGDEC.c" "s3_simd_420.S" "s3_simd_444.S"
                       INCLUDE_DIRS "include")
# Its own code, as upstream ships it: warnings that are not ours to fix
target_compile_options(${COMPONENT_LIB} PRIVATE -Wno-pointer-to-int-cast -Wno-shift-negative-value
                       -Wno-unused-variable -Wno-unused-function)
