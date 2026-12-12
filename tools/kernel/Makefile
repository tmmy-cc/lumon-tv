# SPDX-License-Identifier: GPL-2.0
# make KDIR=<prepared kernel tree> [EXTRA_SYMBOLS=<Module.symvers>]
KDIR ?= /src/linux

all:
	$(MAKE) ARCH=arm64 LLVM=1 CROSS_COMPILE=aarch64-linux-gnu- -C $(KDIR) M=$(CURDIR) \
		$(if $(EXTRA_SYMBOLS),KBUILD_EXTRA_SYMBOLS=$(EXTRA_SYMBOLS)) modules

clean:
	$(MAKE) ARCH=arm64 LLVM=1 -C $(KDIR) M=$(CURDIR) clean
