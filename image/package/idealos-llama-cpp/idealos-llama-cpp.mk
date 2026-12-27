################################################################################
#
# idealos-llama-cpp
#
################################################################################

# Pinned to the release Spike N measured on the Pi (docs/spikes.md). Buildroot's
# own llama-cpp package pins b8117, which reads half as fast and doesn't know
# the Qwen3.5 models.
IDEALOS_LLAMA_CPP_VERSION = v1.2.0
IDEALOS_LLAMA_CPP_SOURCE = llama.cpp-$(IDEALOS_LLAMA_CPP_VERSION).tar.gz
IDEALOS_LLAMA_CPP_SITE = https://github.com/ggml-org/llama.cpp/archive/refs/tags/$(IDEALOS_LLAMA_CPP_VERSION).tar.gz?name=
IDEALOS_LLAMA_CPP_LICENSE = MIT
IDEALOS_LLAMA_CPP_LICENSE_FILES = LICENSE
IDEALOS_LLAMA_CPP_INSTALL_STAGING = YES

# GGML_NATIVE off: the toolchain already targets the board's CPU (the Pi 4's
# Cortex-A72, say), and the build machine has instructions it lacks. No OpenMP (ggml's own thread
# pool), no curl (models are downloaded by modeld, not by llama.cpp).
IDEALOS_LLAMA_CPP_CONF_OPTS = \
	-DBUILD_SHARED_LIBS=ON \
	-DGGML_NATIVE=OFF \
	-DGGML_OPENMP=OFF \
	-DGGML_BLAS=OFF \
	-DGGML_VULKAN=OFF \
	-DLLAMA_CURL=OFF \
	-DLLAMA_BUILD_COMMON=OFF \
	-DLLAMA_BUILD_TESTS=OFF \
	-DLLAMA_BUILD_EXAMPLES=OFF \
	-DLLAMA_BUILD_TOOLS=OFF \
	-DLLAMA_BUILD_SERVER=OFF \
	-DLLAMA_BUILD_APP=OFF \
	-DLLAMA_OPENSSL=OFF \
	-DLLAMA_FATAL_WARNINGS=OFF

ifeq ($(BR2_TOOLCHAIN_HAS_LIBATOMIC),y)
IDEALOS_LLAMA_CPP_CONF_OPTS += -DCMAKE_SHARED_LINKER_FLAGS=-latomic
endif

# With GGML_NATIVE off, ggml still assumes AVX2, FMA, F16C and BMI2 on x86, and the
# library dies of an illegal instruction where they're missing (Celerons and other
# Atom-derived chips). Build for what the board's CPU has.
ifeq ($(BR2_x86_64),y)
IDEALOS_LLAMA_CPP_CONF_OPTS += \
	-DGGML_SSE42=$(if $(BR2_X86_CPU_HAS_SSE42),ON,OFF) \
	-DGGML_AVX=$(if $(BR2_X86_CPU_HAS_AVX),ON,OFF) \
	-DGGML_AVX2=$(if $(BR2_X86_CPU_HAS_AVX2),ON,OFF) \
	-DGGML_BMI2=$(if $(BR2_X86_CPU_HAS_AVX2),ON,OFF) \
	-DGGML_FMA=$(if $(BR2_X86_CPU_HAS_AVX2),ON,OFF) \
	-DGGML_F16C=$(if $(BR2_X86_CPU_HAS_AVX2),ON,OFF)
endif

# Only the libraries reach the image; headers, CMake and pkg-config files stay
# in staging. libidealos-llm is the small C interface modeld's llm-worker opens
# (crates/modeld/llm/llm.c), compiled against these headers.
IDEALOS_LLAMA_CPP_SHIM = $(BR2_EXTERNAL_IDEALOS_PATH)/../crates/modeld/llm/llm.c

define IDEALOS_LLAMA_CPP_INSTALL_TARGET_CMDS
	cp -a $(STAGING_DIR)/usr/lib/libllama.so* $(STAGING_DIR)/usr/lib/libggml*.so* \
		$(TARGET_DIR)/usr/lib/
	$(TARGET_CC) $(TARGET_CFLAGS) -std=c11 -Wall -shared -fPIC $(IDEALOS_LLAMA_CPP_SHIM) \
		-I$(STAGING_DIR)/usr/include -L$(STAGING_DIR)/usr/lib -lllama \
		-o $(TARGET_DIR)/usr/lib/libidealos-llm.so
endef

$(eval $(cmake-package))
