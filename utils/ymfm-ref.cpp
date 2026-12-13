// The reference for audiocore's VGM player (the test `matches_ymfm_bit_for_bit`): a VGM of
// the OPL chips played by C++ ymfm, driven as audiocore drives its port — the chip at its own
// rate (the fastest chip's of the file), a command runs once the chip's time reaches its VGM
// time, the writes one a chip sample — and every chip sample written as 16-bit little-endian
// left and right, the chips summed and clamped.
//
//   ymfm-ref <a.vgm> <a.raw>
//
// Built by utils/ymfm-ref.sh against our copy of ymfm (github.com/extoor/ymfm).

#include "ymfm_opl.h"

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <deque>
#include <fstream>
#include <iterator>
#include <memory>
#include <vector>

namespace {

class Host : public ymfm::ymfm_interface {};

uint32_t le32(const std::vector<uint8_t> &b, size_t at) {
	if (at + 4 > b.size())
		return 0;
	return b[at] | b[at + 1] << 8 | b[at + 2] << 16 | uint32_t(b[at + 3]) << 24;
}

// A command's length in bytes (0: the end, or a broken file).
size_t length(const std::vector<uint8_t> &b, size_t at) {
	uint8_t c = b[at];
	if (c == 0x66)
		return 0;
	if (c == 0x62 || c == 0x63 || (c >= 0x70 && c <= 0x8f))
		return 1;
	if ((c >= 0x30 && c <= 0x3f) || c == 0x4f || c == 0x50 || c == 0x94)
		return 2;
	if ((c >= 0x40 && c <= 0x4e) || (c >= 0x51 && c <= 0x5f) || c == 0x61 || (c >= 0xa0 && c <= 0xbf))
		return 3;
	if (c >= 0xc0 && c <= 0xdf)
		return 4;
	if (c == 0x90 || c == 0x91 || c == 0x95 || c >= 0xe0)
		return 5;
	if (c == 0x92)
		return 6;
	if (c == 0x93)
		return 11;
	if (c == 0x68)
		return 12;
	if (c == 0x67)
		return 7 + (le32(b, at + 3) & 0x7fffffff);
	return 1;
}

uint64_t wait_of(const std::vector<uint8_t> &b, size_t at) {
	uint8_t c = b[at];
	if (c == 0x61)
		return at + 2 < b.size() ? b[at + 1] | b[at + 2] << 8 : 0;
	if (c == 0x62)
		return 735;
	if (c == 0x63)
		return 882;
	if (c >= 0x70 && c <= 0x7f)
		return (c & 15) + 1;
	if (c >= 0x80 && c <= 0x8f)
		return c & 15;
	return 0;
}

struct Write {
	int chip;
	uint8_t port, reg, val;
};

} // namespace

int main(int argc, char **argv) {
	if (argc != 3) {
		std::fprintf(stderr, "использование: ymfm-ref <a.vgm> <a.raw>\n");
		return 2;
	}
	std::ifstream in(argv[1], std::ios::binary);
	std::vector<uint8_t> b((std::istreambuf_iterator<char>(in)), {});
	if (b.size() < 0x40 || le32(b, 0) != 0x206d6756) {
		std::fprintf(stderr, "%s: не VGM\n", argv[1]);
		return 1;
	}
	uint32_t version = le32(b, 0x08);
	size_t start = version >= 0x150 && le32(b, 0x34) ? 0x34 + le32(b, 0x34) : 0x40;
	size_t end = le32(b, 0x04) ? 0x04 + le32(b, 0x04) : b.size();
	end = std::min(end, b.size());
	start = std::min(start, end);
	auto clock = [&](size_t at) { return at + 4 <= start ? le32(b, at) & 0x3fffffff : 0; };
	uint32_t ymf262 = clock(0x5c), ym3812 = clock(0x50), opl = std::max(clock(0x54), clock(0x58));
	uint64_t total = le32(b, 0x18);

	Host host;
	std::unique_ptr<ymfm::ymf262> opl3;
	std::unique_ptr<ymfm::ym3812> opl2;
	std::unique_ptr<ymfm::ym3526> opl1;
	uint32_t rate = 0;
	uint64_t clk = 0;
	if (ymf262) {
		opl3 = std::make_unique<ymfm::ymf262>(host);
		opl3->reset();
		rate = opl3->sample_rate(ymf262);
		clk = ymf262;
	}
	if (ym3812) {
		opl2 = std::make_unique<ymfm::ym3812>(host);
		opl2->reset();
		if (opl2->sample_rate(ym3812) > rate) {
			rate = opl2->sample_rate(ym3812);
			clk = ym3812;
		}
	}
	if (opl) {
		opl1 = std::make_unique<ymfm::ym3526>(host);
		opl1->reset();
		if (opl1->sample_rate(opl) > rate) {
			rate = opl1->sample_rate(opl);
			clk = opl;
		}
	}
	if (!rate) {
		std::fprintf(stderr, "%s: нет чипа OPL\n", argv[1]);
		return 1;
	}
	uint64_t div = std::max<uint64_t>(clk / rate, 1);
	uint64_t samples = uint64_t((unsigned __int128)total * clk / (44100 * (unsigned __int128)div));

	auto write = [&](const Write &w) {
		// ymfm's OPL chips: an address write, then a data write (port 1: the OPL3's high bank)
		if (w.chip == 0) {
			opl3->write(w.port * 2, w.reg);
			opl3->write(w.port * 2 + 1, w.val);
		} else if (w.chip == 1 && opl2) {
			opl2->write(0, w.reg);
			opl2->write(1, w.val);
		} else if (w.chip == 2 && opl1) {
			opl1->write(0, w.reg);
			opl1->write(1, w.val);
		}
	};

	std::deque<Write> writes;
	size_t at = start;
	uint64_t vgm_pos = 0;
	bool done = false;
	std::FILE *out = std::fopen(argv[2], "wb");
	if (!out) {
		std::perror(argv[2]);
		return 1;
	}
	for (uint64_t pos = 0; total ? pos < samples : !done || pos * 44100 * div / clk < vgm_pos; pos++) {
		uint64_t t = pos * 44100 * div / clk;
		while (!done && vgm_pos <= t) {
			if (at >= end) {
				done = true;
				break;
			}
			size_t n = length(b, at);
			if (!n || (b[at] != 0x67 && at + n > end)) {
				done = true;
				break;
			}
			uint8_t c = b[at];
			int chip = c == 0x5e || c == 0x5f ? 0 : c == 0x5a ? 1 : c == 0x5b || c == 0x5c ? 2 : -1;
			if (chip >= 0 && (chip != 0 || opl3))
				writes.push_back({chip, uint8_t(c == 0x5f), b[at + 1], b[at + 2]});
			vgm_pos += wait_of(b, at);
			at += n;
		}
		if (!writes.empty()) {
			write(writes.front());
			writes.pop_front();
		}
		int32_t l = 0, r = 0;
		if (opl3) {
			ymfm::ymf262::output_data o;
			opl3->generate(&o);
			l += o.data[0];
			r += o.data[1];
		}
		if (opl2) {
			ymfm::ym3812::output_data o;
			opl2->generate(&o);
			l += o.data[0];
			r += o.data[0];
		}
		if (opl1) {
			ymfm::ym3526::output_data o;
			opl1->generate(&o);
			l += o.data[0];
			r += o.data[0];
		}
		int16_t s[2] = {int16_t(std::clamp(l, -32768, 32767)), int16_t(std::clamp(r, -32768, 32767))};
		uint8_t bytes[4] = {uint8_t(s[0]), uint8_t(uint16_t(s[0]) >> 8), uint8_t(s[1]), uint8_t(uint16_t(s[1]) >> 8)};
		std::fwrite(bytes, 1, 4, out);
	}
	std::fclose(out);
	return 0;
}
