//! A Zilog Z80, our own, from the processor's documented and undocumented behaviour (the
//! instruction set by its x/y/z bit fields; the flags' bits 3 and 5; the index registers'
//! halves; the T-states of every instruction): enough to run the music players of `.ay`
//! files (`ayemul`). Memory is a flat 64 KB; the ports go to an `Io`.

/// The ports, as the machine wires them.
pub trait Io {
    fn input(&mut self, port: u16) -> u8;
    fn output(&mut self, port: u16, value: u8);
}

const C: u8 = 0x01;
const N: u8 = 0x02;
const PV: u8 = 0x04;
const X: u8 = 0x08;
const H: u8 = 0x10;
const Y: u8 = 0x20;
const Z: u8 = 0x40;
const S: u8 = 0x80;

/// Sign, zero and the undocumented bits 3 and 5 of a result.
fn sz(v: u8) -> u8 {
    (v & (S | X | Y)) | if v == 0 { Z } else { 0 }
}

fn parity(v: u8) -> u8 {
    if v.count_ones().is_multiple_of(2) {
        PV
    } else {
        0
    }
}

fn szp(v: u8) -> u8 {
    sz(v) | parity(v)
}

/// Which register pair stands for HL: HL itself, IX after 0xDD, IY after 0xFD.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Idx {
    Hl,
    Ix,
    Iy,
}

#[derive(Clone)]
pub struct Z80 {
    pub mem: Box<[u8; 0x10000]>,
    pub a: u8,
    pub f: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    pub e: u8,
    pub h: u8,
    pub l: u8,
    /// The other set: AF', BC', DE', HL'.
    pub alt: [u16; 4],
    pub ix: u16,
    pub iy: u16,
    pub sp: u16,
    pub pc: u16,
    pub i: u8,
    pub r: u8,
    pub iff1: bool,
    pub iff2: bool,
    pub im: u8,
    pub halted: bool,
    /// An EI just ran: no interrupt before the next instruction.
    ei: bool,
}

impl Default for Z80 {
    fn default() -> Self {
        Self::new()
    }
}

impl Z80 {
    pub fn new() -> Self {
        Self {
            mem: Box::new([0; 0x10000]),
            a: 0,
            f: 0,
            b: 0,
            c: 0,
            d: 0,
            e: 0,
            h: 0,
            l: 0,
            alt: [0; 4],
            ix: 0,
            iy: 0,
            sp: 0,
            pc: 0,
            i: 0,
            r: 0,
            iff1: false,
            iff2: false,
            im: 0,
            halted: false,
            ei: false,
        }
    }

    fn rd(&self, a: u16) -> u8 {
        self.mem[usize::from(a)]
    }
    fn wr(&mut self, a: u16, v: u8) {
        self.mem[usize::from(a)] = v;
    }
    fn rd16(&self, a: u16) -> u16 {
        u16::from_le_bytes([self.rd(a), self.rd(a.wrapping_add(1))])
    }
    fn wr16(&mut self, a: u16, v: u16) {
        let [lo, hi] = v.to_le_bytes();
        self.wr(a, lo);
        self.wr(a.wrapping_add(1), hi);
    }
    fn imm(&mut self) -> u8 {
        let v = self.rd(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }
    fn imm16(&mut self) -> u16 {
        let v = self.rd16(self.pc);
        self.pc = self.pc.wrapping_add(2);
        v
    }
    fn push(&mut self, v: u16) {
        self.sp = self.sp.wrapping_sub(2);
        self.wr16(self.sp, v);
    }
    fn pop(&mut self) -> u16 {
        let v = self.rd16(self.sp);
        self.sp = self.sp.wrapping_add(2);
        v
    }
    fn fetch(&mut self) -> u8 {
        self.r = (self.r & 0x80) | (self.r.wrapping_add(1) & 0x7F);
        self.imm()
    }

    pub fn af(&self) -> u16 {
        u16::from_be_bytes([self.a, self.f])
    }
    pub fn bc(&self) -> u16 {
        u16::from_be_bytes([self.b, self.c])
    }
    pub fn de(&self) -> u16 {
        u16::from_be_bytes([self.d, self.e])
    }
    pub fn hl(&self) -> u16 {
        u16::from_be_bytes([self.h, self.l])
    }
    pub fn set_af(&mut self, v: u16) {
        [self.a, self.f] = v.to_be_bytes();
    }
    pub fn set_bc(&mut self, v: u16) {
        [self.b, self.c] = v.to_be_bytes();
    }
    pub fn set_de(&mut self, v: u16) {
        [self.d, self.e] = v.to_be_bytes();
    }
    pub fn set_hl(&mut self, v: u16) {
        [self.h, self.l] = v.to_be_bytes();
    }

    fn xy(&self, x: Idx) -> u16 {
        match x {
            Idx::Hl => self.hl(),
            Idx::Ix => self.ix,
            Idx::Iy => self.iy,
        }
    }
    fn set_xy(&mut self, x: Idx, v: u16) {
        match x {
            Idx::Hl => self.set_hl(v),
            Idx::Ix => self.ix = v,
            Idx::Iy => self.iy = v,
        }
    }

    /// Register pair `p` of the table BC, DE, HL (or IX, IY), SP.
    fn rp(&self, p: u8, x: Idx) -> u16 {
        match p {
            0 => self.bc(),
            1 => self.de(),
            2 => self.xy(x),
            _ => self.sp,
        }
    }
    fn set_rp(&mut self, p: u8, x: Idx, v: u16) {
        match p {
            0 => self.set_bc(v),
            1 => self.set_de(v),
            2 => self.set_xy(x, v),
            _ => self.sp = v,
        }
    }
    /// The same with AF in place of SP (PUSH, POP).
    fn rp2(&self, p: u8, x: Idx) -> u16 {
        if p == 3 { self.af() } else { self.rp(p, x) }
    }
    fn set_rp2(&mut self, p: u8, x: Idx, v: u16) {
        if p == 3 {
            self.set_af(v)
        } else {
            self.set_rp(p, x, v)
        }
    }

    /// The address of (HL), or (IX+d) / (IY+d) reading d.
    fn addr(&mut self, x: Idx) -> u16 {
        match x {
            Idx::Hl => self.hl(),
            _ => {
                let d = self.imm() as i8;
                self.xy(x).wrapping_add_signed(i16::from(d))
            }
        }
    }

    /// Register `r` (0 B, 1 C, 2 D, 3 E, 4 H, 5 L, 7 A) not 6; H and L as the index
    /// register's halves under a prefix.
    fn reg(&self, r: u8, x: Idx) -> u8 {
        match r {
            0 => self.b,
            1 => self.c,
            2 => self.d,
            3 => self.e,
            4 => (self.xy(x) >> 8) as u8,
            5 => self.xy(x) as u8,
            _ => self.a,
        }
    }
    fn set_reg(&mut self, r: u8, x: Idx, v: u8) {
        match r {
            0 => self.b = v,
            1 => self.c = v,
            2 => self.d = v,
            3 => self.e = v,
            4 => {
                let w = self.xy(x);
                self.set_xy(x, (w & 0xFF) | (u16::from(v) << 8));
            }
            5 => {
                let w = self.xy(x);
                self.set_xy(x, (w & 0xFF00) | u16::from(v));
            }
            _ => self.a = v,
        }
    }

    fn cond(&self, y: u8) -> bool {
        let f = self.f;
        match y {
            0 => f & Z == 0,
            1 => f & Z != 0,
            2 => f & C == 0,
            3 => f & C != 0,
            4 => f & PV == 0,
            5 => f & PV != 0,
            6 => f & S == 0,
            _ => f & S != 0,
        }
    }

    // --- arithmetic ---

    fn add8(&mut self, v: u8, carry: bool) {
        let a = self.a;
        let r = u16::from(a) + u16::from(v) + u16::from(carry);
        let res = r as u8;
        self.f = sz(res)
            | if (a ^ v ^ res) & 0x10 != 0 { H } else { 0 }
            | if (a ^ res) & (v ^ res) & 0x80 != 0 {
                PV
            } else {
                0
            }
            | if r > 0xFF { C } else { 0 };
        self.a = res;
    }
    fn sub8(&mut self, v: u8, carry: bool, store: bool) {
        let a = self.a;
        let r = i16::from(a) - i16::from(v) - i16::from(carry);
        let res = r as u8;
        let f = (sz(res) & !(X | Y))
            | N
            | if (a ^ v ^ res) & 0x10 != 0 { H } else { 0 }
            | if (a ^ v) & (a ^ res) & 0x80 != 0 {
                PV
            } else {
                0
            }
            | if r < 0 { C } else { 0 };
        if store {
            self.f = f | (res & (X | Y));
            self.a = res;
        } else {
            // CP: bits 3 and 5 from the operand
            self.f = f | (v & (X | Y));
        }
    }
    fn alu(&mut self, op: u8, v: u8) {
        match op {
            0 => self.add8(v, false),
            1 => self.add8(v, self.f & C != 0),
            2 => self.sub8(v, false, true),
            3 => self.sub8(v, self.f & C != 0, true),
            4 => {
                self.a &= v;
                self.f = szp(self.a) | H;
            }
            5 => {
                self.a ^= v;
                self.f = szp(self.a);
            }
            6 => {
                self.a |= v;
                self.f = szp(self.a);
            }
            _ => self.sub8(v, false, false),
        }
    }
    fn inc8(&mut self, v: u8) -> u8 {
        let r = v.wrapping_add(1);
        self.f = (self.f & C)
            | sz(r)
            | if v & 0x0F == 0x0F { H } else { 0 }
            | if v == 0x7F { PV } else { 0 };
        r
    }
    fn dec8(&mut self, v: u8) -> u8 {
        let r = v.wrapping_sub(1);
        self.f = (self.f & C)
            | N
            | sz(r)
            | if v & 0x0F == 0 { H } else { 0 }
            | if v == 0x80 { PV } else { 0 };
        r
    }
    fn add16(&mut self, a: u16, b: u16) -> u16 {
        let r = u32::from(a) + u32::from(b);
        let res = r as u16;
        self.f = (self.f & (S | Z | PV))
            | ((res >> 8) as u8 & (X | Y))
            | if (a ^ b ^ res) & 0x1000 != 0 { H } else { 0 }
            | if r > 0xFFFF { C } else { 0 };
        res
    }
    fn adc16(&mut self, b: u16) {
        let a = self.hl();
        let r = u32::from(a) + u32::from(b) + u32::from(self.f & C);
        let res = r as u16;
        self.f = ((res >> 8) as u8 & (S | X | Y))
            | if res == 0 { Z } else { 0 }
            | if (a ^ b ^ res) & 0x1000 != 0 { H } else { 0 }
            | if (a ^ res) & (b ^ res) & 0x8000 != 0 {
                PV
            } else {
                0
            }
            | if r > 0xFFFF { C } else { 0 };
        self.set_hl(res);
    }
    fn sbc16(&mut self, b: u16) {
        let a = self.hl();
        let r = i32::from(a) - i32::from(b) - i32::from(self.f & C);
        let res = r as u16;
        self.f = ((res >> 8) as u8 & (S | X | Y))
            | N
            | if res == 0 { Z } else { 0 }
            | if (a ^ b ^ res) & 0x1000 != 0 { H } else { 0 }
            | if (a ^ b) & (a ^ res) & 0x8000 != 0 {
                PV
            } else {
                0
            }
            | if r < 0 { C } else { 0 };
        self.set_hl(res);
    }
    /// CB rotations and shifts: RLC RRC RL RR SLA SRA SLL SRL.
    fn rot(&mut self, op: u8, v: u8) -> u8 {
        let c = self.f & C != 0;
        let (r, out) = match op {
            0 => (v.rotate_left(1), v & 0x80 != 0),
            1 => (v.rotate_right(1), v & 1 != 0),
            2 => ((v << 1) | u8::from(c), v & 0x80 != 0),
            3 => ((v >> 1) | (u8::from(c) << 7), v & 1 != 0),
            4 => (v << 1, v & 0x80 != 0),
            5 => ((v >> 1) | (v & 0x80), v & 1 != 0),
            6 => ((v << 1) | 1, v & 0x80 != 0),
            _ => (v >> 1, v & 1 != 0),
        };
        self.f = szp(r) | if out { C } else { 0 };
        r
    }
    fn bit(&mut self, n: u8, v: u8, xy: u8) {
        let r = v & (1 << n);
        self.f = (self.f & C) | H | (r & S) | if r == 0 { Z | PV } else { 0 } | (xy & (X | Y));
    }
    fn daa(&mut self) {
        let a = self.a;
        let (mut adj, mut carry) = (0u8, self.f & C != 0);
        if self.f & H != 0 || a & 0x0F > 9 {
            adj |= 0x06;
        }
        if carry || a > 0x99 {
            adj |= 0x60;
            carry = true;
        }
        let r = if self.f & N != 0 {
            a.wrapping_sub(adj)
        } else {
            a.wrapping_add(adj)
        };
        self.f = (self.f & N)
            | szp(r)
            | if (a ^ r) & 0x10 != 0 { H } else { 0 }
            | if carry { C } else { 0 };
        self.a = r;
    }

    /// An interrupt request: taken if enabled (not right after EI); returns its T-states
    /// (0: not taken).
    pub fn interrupt(&mut self) -> u32 {
        if !self.iff1 || self.ei {
            return 0;
        }
        if self.halted {
            self.halted = false;
            self.pc = self.pc.wrapping_add(1);
        }
        self.iff1 = false;
        self.iff2 = false;
        self.r = (self.r & 0x80) | (self.r.wrapping_add(1) & 0x7F);
        self.push(self.pc);
        if self.im == 2 {
            // the data bus floats high: the vector at I·256 + 0xFF
            self.pc = self.rd16(u16::from_be_bytes([self.i, 0xFF]));
            19
        } else {
            self.pc = 0x38;
            13
        }
    }

    /// One instruction (or 4 T-states of HALT); returns its T-states.
    pub fn step(&mut self, io: &mut impl Io) -> u32 {
        self.ei = false;
        if self.halted {
            self.r = (self.r & 0x80) | (self.r.wrapping_add(1) & 0x7F);
            return 4;
        }
        let mut x = Idx::Hl;
        let mut extra = 0;
        let mut op = self.fetch();
        // prefixes: the last DD or FD counts
        while op == 0xDD || op == 0xFD {
            x = if op == 0xDD { Idx::Ix } else { Idx::Iy };
            extra += 4;
            op = self.fetch();
        }
        extra
            + match op {
                0xCB => self.cb(x),
                0xED => self.ed(io),
                _ => self.main(op, x, io),
            }
    }

    fn main(&mut self, op: u8, x: Idx, io: &mut impl Io) -> u32 {
        let (xx, y, z) = (op >> 6, (op >> 3) & 7, op & 7);
        let (p, q) = (y >> 1, y & 1);
        // an (IX+d) operand costs 8 more than (HL) (the prefix's 4 aside)
        let ixd = if x == Idx::Hl { 0 } else { 8 };
        match xx {
            0 => match z {
                0 => match y {
                    0 => 4,
                    1 => {
                        let af = self.af();
                        self.set_af(self.alt[0]);
                        self.alt[0] = af;
                        4
                    }
                    2 => {
                        let d = self.imm() as i8;
                        self.b = self.b.wrapping_sub(1);
                        if self.b != 0 {
                            self.pc = self.pc.wrapping_add_signed(i16::from(d));
                            13
                        } else {
                            8
                        }
                    }
                    3 => {
                        let d = self.imm() as i8;
                        self.pc = self.pc.wrapping_add_signed(i16::from(d));
                        12
                    }
                    _ => {
                        let d = self.imm() as i8;
                        if self.cond(y - 4) {
                            self.pc = self.pc.wrapping_add_signed(i16::from(d));
                            12
                        } else {
                            7
                        }
                    }
                },
                1 => {
                    if q == 0 {
                        let v = self.imm16();
                        self.set_rp(p, x, v);
                        10
                    } else {
                        let r = self.add16(self.xy(x), self.rp(p, x));
                        self.set_xy(x, r);
                        11
                    }
                }
                2 => match y {
                    0 => {
                        self.wr(self.bc(), self.a);
                        7
                    }
                    1 => {
                        self.a = self.rd(self.bc());
                        7
                    }
                    2 => {
                        self.wr(self.de(), self.a);
                        7
                    }
                    3 => {
                        self.a = self.rd(self.de());
                        7
                    }
                    4 => {
                        let a = self.imm16();
                        self.wr16(a, self.xy(x));
                        16
                    }
                    5 => {
                        let a = self.imm16();
                        let v = self.rd16(a);
                        self.set_xy(x, v);
                        16
                    }
                    6 => {
                        let a = self.imm16();
                        self.wr(a, self.a);
                        13
                    }
                    _ => {
                        let a = self.imm16();
                        self.a = self.rd(a);
                        13
                    }
                },
                3 => {
                    let v = self.rp(p, x);
                    let v = if q == 0 {
                        v.wrapping_add(1)
                    } else {
                        v.wrapping_sub(1)
                    };
                    self.set_rp(p, x, v);
                    6
                }
                4 | 5 => {
                    let inc = z == 4;
                    if y == 6 {
                        let a = self.addr(x);
                        let v = self.rd(a);
                        let r = if inc { self.inc8(v) } else { self.dec8(v) };
                        self.wr(a, r);
                        11 + ixd
                    } else {
                        let v = self.reg(y, x);
                        let r = if inc { self.inc8(v) } else { self.dec8(v) };
                        self.set_reg(y, x, r);
                        4
                    }
                }
                6 => {
                    if y == 6 {
                        let a = self.addr(x);
                        let v = self.imm();
                        self.wr(a, v);
                        10 + if x == Idx::Hl { 0 } else { 5 }
                    } else {
                        let v = self.imm();
                        self.set_reg(y, x, v);
                        7
                    }
                }
                _ => {
                    match y {
                        0..=3 => {
                            let a = self.a;
                            let c = self.f & C != 0;
                            let (r, out) = match y {
                                0 => (a.rotate_left(1), a & 0x80 != 0),
                                1 => (a.rotate_right(1), a & 1 != 0),
                                2 => ((a << 1) | u8::from(c), a & 0x80 != 0),
                                _ => ((a >> 1) | (u8::from(c) << 7), a & 1 != 0),
                            };
                            self.a = r;
                            self.f =
                                (self.f & (S | Z | PV)) | (r & (X | Y)) | if out { C } else { 0 };
                        }
                        4 => self.daa(),
                        5 => {
                            self.a = !self.a;
                            self.f = (self.f & (S | Z | PV | C)) | H | N | (self.a & (X | Y));
                        }
                        6 => {
                            self.f = (self.f & (S | Z | PV)) | C | (self.a & (X | Y));
                        }
                        _ => {
                            let c = self.f & C;
                            self.f = (self.f & (S | Z | PV))
                                | (self.a & (X | Y))
                                | if c != 0 { H } else { C };
                        }
                    }
                    4
                }
            },
            1 => {
                if op == 0x76 {
                    self.halted = true;
                    self.pc = self.pc.wrapping_sub(1);
                    4
                } else if y == 6 {
                    let a = self.addr(x);
                    self.wr(a, self.reg(z, Idx::Hl));
                    7 + ixd
                } else if z == 6 {
                    let a = self.addr(x);
                    let v = self.rd(a);
                    self.set_reg(y, Idx::Hl, v);
                    7 + ixd
                } else {
                    let v = self.reg(z, x);
                    self.set_reg(y, x, v);
                    4
                }
            }
            2 => {
                if z == 6 {
                    let a = self.addr(x);
                    let v = self.rd(a);
                    self.alu(y, v);
                    7 + ixd
                } else {
                    let v = self.reg(z, x);
                    self.alu(y, v);
                    4
                }
            }
            _ => match z {
                0 => {
                    if self.cond(y) {
                        self.pc = self.pop();
                        11
                    } else {
                        5
                    }
                }
                1 => {
                    if q == 0 {
                        let v = self.pop();
                        self.set_rp2(p, x, v);
                        10
                    } else {
                        match p {
                            0 => {
                                self.pc = self.pop();
                                10
                            }
                            1 => {
                                let (bc, de, hl) = (self.bc(), self.de(), self.hl());
                                self.set_bc(self.alt[1]);
                                self.set_de(self.alt[2]);
                                self.set_hl(self.alt[3]);
                                self.alt[1] = bc;
                                self.alt[2] = de;
                                self.alt[3] = hl;
                                4
                            }
                            2 => {
                                self.pc = self.xy(x);
                                4
                            }
                            _ => {
                                self.sp = self.xy(x);
                                6
                            }
                        }
                    }
                }
                2 => {
                    let a = self.imm16();
                    if self.cond(y) {
                        self.pc = a;
                    }
                    10
                }
                3 => match y {
                    0 => {
                        self.pc = self.imm16();
                        10
                    }
                    // 1: CB, handled before
                    2 => {
                        let n = self.imm();
                        io.output(u16::from_be_bytes([self.a, n]), self.a);
                        11
                    }
                    3 => {
                        let n = self.imm();
                        self.a = io.input(u16::from_be_bytes([self.a, n]));
                        11
                    }
                    4 => {
                        let v = self.rd16(self.sp);
                        self.wr16(self.sp, self.xy(x));
                        self.set_xy(x, v);
                        19
                    }
                    5 => {
                        let de = self.de();
                        self.set_de(self.hl());
                        self.set_hl(de);
                        4
                    }
                    6 => {
                        self.iff1 = false;
                        self.iff2 = false;
                        4
                    }
                    _ => {
                        self.iff1 = true;
                        self.iff2 = true;
                        self.ei = true;
                        4
                    }
                },
                4 => {
                    let a = self.imm16();
                    if self.cond(y) {
                        self.push(self.pc);
                        self.pc = a;
                        17
                    } else {
                        10
                    }
                }
                5 => {
                    if q == 0 {
                        self.push(self.rp2(p, x));
                        11
                    } else {
                        // p 0: CALL (DD, ED, FD were taken before)
                        let a = self.imm16();
                        self.push(self.pc);
                        self.pc = a;
                        17
                    }
                }
                6 => {
                    let v = self.imm();
                    self.alu(y, v);
                    7
                }
                _ => {
                    self.push(self.pc);
                    self.pc = u16::from(y) * 8;
                    11
                }
            },
        }
    }

    fn cb(&mut self, x: Idx) -> u32 {
        if x != Idx::Hl {
            // DD CB d op: the operand always (IX+d); the result also into a register
            // unless that is 6
            let a = self.addr(x);
            let op = self.imm();
            let (xx, y, z) = (op >> 6, (op >> 3) & 7, op & 7);
            let v = self.rd(a);
            let r = match xx {
                0 => self.rot(y, v),
                1 => {
                    self.bit(y, v, (a >> 8) as u8);
                    return 16;
                }
                2 => v & !(1 << y),
                _ => v | (1 << y),
            };
            self.wr(a, r);
            if z != 6 {
                self.set_reg(z, Idx::Hl, r);
            }
            return 19;
        }
        let op = self.fetch();
        let (xx, y, z) = (op >> 6, (op >> 3) & 7, op & 7);
        let hl = self.hl();
        let v = if z == 6 { self.rd(hl) } else { self.reg(z, x) };
        let r = match xx {
            0 => self.rot(y, v),
            1 => {
                self.bit(y, v, if z == 6 { (hl >> 8) as u8 } else { v });
                return if z == 6 { 12 } else { 8 };
            }
            2 => v & !(1 << y),
            _ => v | (1 << y),
        };
        if z == 6 {
            self.wr(hl, r);
            15
        } else {
            self.set_reg(z, x, r);
            8
        }
    }

    fn ed(&mut self, io: &mut impl Io) -> u32 {
        let op = self.fetch();
        let (xx, y, z) = (op >> 6, (op >> 3) & 7, op & 7);
        let (p, q) = (y >> 1, y & 1);
        match xx {
            1 => match z {
                0 => {
                    let v = io.input(self.bc());
                    if y != 6 {
                        self.set_reg(y, Idx::Hl, v);
                    }
                    self.f = (self.f & C) | szp(v);
                    12
                }
                1 => {
                    let v = if y == 6 { 0 } else { self.reg(y, Idx::Hl) };
                    io.output(self.bc(), v);
                    12
                }
                2 => {
                    let v = self.rp(p, Idx::Hl);
                    if q == 0 {
                        self.sbc16(v)
                    } else {
                        self.adc16(v)
                    }
                    15
                }
                3 => {
                    let a = self.imm16();
                    if q == 0 {
                        self.wr16(a, self.rp(p, Idx::Hl));
                    } else {
                        let v = self.rd16(a);
                        self.set_rp(p, Idx::Hl, v);
                    }
                    20
                }
                4 => {
                    let a = self.a;
                    self.a = 0;
                    self.sub8(a, false, true);
                    8
                }
                5 => {
                    self.pc = self.pop();
                    self.iff1 = self.iff2;
                    14
                }
                6 => {
                    self.im = match y & 3 {
                        2 => 1,
                        3 => 2,
                        _ => 0,
                    };
                    8
                }
                _ => match y {
                    0 => {
                        self.i = self.a;
                        9
                    }
                    1 => {
                        self.r = self.a;
                        9
                    }
                    2 | 3 => {
                        self.a = if y == 2 { self.i } else { self.r };
                        self.f = (self.f & C) | sz(self.a) | if self.iff2 { PV } else { 0 };
                        9
                    }
                    4 | 5 => {
                        // RRD, RLD
                        let hl = self.hl();
                        let m = self.rd(hl);
                        let a = self.a;
                        let (na, nm) = if y == 4 {
                            ((a & 0xF0) | (m & 0x0F), (a << 4) | (m >> 4))
                        } else {
                            ((a & 0xF0) | (m >> 4), (m << 4) | (a & 0x0F))
                        };
                        self.a = na;
                        self.wr(hl, nm);
                        self.f = (self.f & C) | szp(na);
                        18
                    }
                    _ => 8,
                },
            },
            2 if y >= 4 && z <= 3 => self.block(y, z, io),
            _ => 8,
        }
    }

    /// LDI, CPI, INI, OUTI and their D and repeating forms.
    fn block(&mut self, y: u8, z: u8, io: &mut impl Io) -> u32 {
        let dec = y & 1 != 0;
        let repeat = y >= 6;
        let step = |v: u16| {
            if dec {
                v.wrapping_sub(1)
            } else {
                v.wrapping_add(1)
            }
        };
        let again = match z {
            0 => {
                let v = self.rd(self.hl());
                self.wr(self.de(), v);
                self.set_hl(step(self.hl()));
                self.set_de(step(self.de()));
                let bc = self.bc().wrapping_sub(1);
                self.set_bc(bc);
                let n = v.wrapping_add(self.a);
                self.f = (self.f & (S | Z | C))
                    | (n & X)
                    | ((n << 4) & Y)
                    | if bc != 0 { PV } else { 0 };
                bc != 0
            }
            1 => {
                let v = self.rd(self.hl());
                let r = self.a.wrapping_sub(v);
                let half = (self.a ^ v ^ r) & 0x10 != 0;
                self.set_hl(step(self.hl()));
                let bc = self.bc().wrapping_sub(1);
                self.set_bc(bc);
                let n = r.wrapping_sub(u8::from(half));
                self.f = (self.f & C)
                    | N
                    | (r & S)
                    | if r == 0 { Z } else { 0 }
                    | if half { H } else { 0 }
                    | (n & X)
                    | ((n << 4) & Y)
                    | if bc != 0 { PV } else { 0 };
                bc != 0 && r != 0
            }
            2 => {
                let v = io.input(self.bc());
                self.wr(self.hl(), v);
                self.set_hl(step(self.hl()));
                self.b = self.b.wrapping_sub(1);
                self.f = (self.f & C) | N | sz(self.b);
                self.b != 0
            }
            _ => {
                let v = self.rd(self.hl());
                self.b = self.b.wrapping_sub(1);
                io.output(self.bc(), v);
                self.set_hl(step(self.hl()));
                self.f = (self.f & C) | N | sz(self.b);
                self.b != 0
            }
        };
        if repeat && again {
            self.pc = self.pc.wrapping_sub(2);
            21
        } else {
            16
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ports(Vec<(u16, u8)>);
    impl Io for Ports {
        fn input(&mut self, _: u16) -> u8 {
            0xFF
        }
        fn output(&mut self, port: u16, v: u8) {
            self.0.push((port, v));
        }
    }

    fn run(code: &[u8], steps: usize) -> (Z80, Ports) {
        let mut z = Z80::new();
        z.mem[0x8000..0x8000 + code.len()].copy_from_slice(code);
        z.pc = 0x8000;
        z.sp = 0xFF00;
        let mut p = Ports(Vec::new());
        for _ in 0..steps {
            z.step(&mut p);
        }
        (z, p)
    }

    #[test]
    fn arithmetic_and_flags() {
        // LD A,0x7F; ADD A,1 → 0x80: S, H, V
        let (z, _) = run(&[0x3E, 0x7F, 0xC6, 0x01], 2);
        assert_eq!((z.a, z.f & (S | Z | H | PV | N | C)), (0x80, S | H | PV));
        // LD A,0; SUB 1 → 0xFF: S, H, N, C
        let (z, _) = run(&[0x3E, 0x00, 0xD6, 0x01], 2);
        assert_eq!((z.a, z.f & (S | Z | H | PV | N | C)), (0xFF, S | H | N | C));
        // DAA after 0x15 + 0x27 = 0x42
        let (z, _) = run(&[0x3E, 0x15, 0xC6, 0x27, 0x27], 3);
        assert_eq!(z.a, 0x42);
        // LD HL,0xFFFF; LD BC,1; ADD HL,BC → 0, carry
        let (z, _) = run(&[0x21, 0xFF, 0xFF, 0x01, 0x01, 0x00, 0x09], 3);
        assert_eq!((z.hl(), z.f & C), (0, C));
        // SBC HL,DE with carry: 0x1000 - 0x0FFF - 1 = 0, Z
        let (z, _) = run(&[0x21, 0x00, 0x10, 0x11, 0xFF, 0x0F, 0x37, 0xED, 0x52], 4);
        assert_eq!((z.hl(), z.f & (Z | N)), (0, Z | N));
    }

    #[test]
    fn index_registers_and_ports() {
        // LD IX,0x9000; LD (IX+5),0x42; LD A,(IX+5); INC (IX+5); LD E,(IX+5);
        // LD IXH,0x12 (DD 26 12); LD BC,0xFFFD; OUT (C),A
        let code = [
            0xDD, 0x21, 0x00, 0x90, 0xDD, 0x36, 0x05, 0x42, 0xDD, 0x7E, 0x05, 0xDD, 0x34, 0x05,
            0xDD, 0x5E, 0x05, 0xDD, 0x26, 0x12, 0x01, 0xFD, 0xFF, 0xED, 0x79,
        ];
        let (z, p) = run(&code, 8);
        assert_eq!((z.a, z.e, z.mem[0x9005], z.ix), (0x42, 0x43, 0x43, 0x1200));
        assert_eq!(p.0, vec![(0xFFFD, 0x42)]);
        // RES 0,(IX+5) with the result also into C: DD CB 05 81
        let (z, _) = run(
            &[
                0xDD, 0x21, 0x00, 0x90, 0xDD, 0x36, 0x05, 0xFF, 0xDD, 0xCB, 0x05, 0x81,
            ],
            3,
        );
        assert_eq!((z.mem[0x9005], z.c), (0xFE, 0xFE));
    }

    #[test]
    fn calls_blocks_and_interrupts() {
        // LD HL,0x9000; LD DE,0x9100; LD BC,3; LDIR; CALL 0x8020 (RET there); HALT
        let mut code = vec![
            0x21, 0x00, 0x90, 0x11, 0x00, 0x91, 0x01, 0x03, 0x00, 0xED, 0xB0, 0xCD, 0x20, 0x80,
            0x76,
        ];
        code.resize(0x20, 0);
        code.push(0xC9);
        let mut z = Z80::new();
        z.mem[0x8000..0x8000 + code.len()].copy_from_slice(&code);
        z.mem[0x9000..0x9003].copy_from_slice(&[1, 2, 3]);
        z.mem[0x38] = 0xC9;
        z.pc = 0x8000;
        z.sp = 0xFF00;
        z.im = 1;
        let mut p = Ports(Vec::new());
        let mut t = 0;
        for _ in 0..12 {
            t += z.step(&mut p);
        }
        assert_eq!(&z.mem[0x9100..0x9103], &[1, 2, 3]);
        assert!(z.halted && z.bc() == 0);
        // 10 + 10 + 10 + 21 + 21 + 16 + 17 + 10 + halts
        assert!(t >= 115);
        assert_eq!(z.interrupt(), 0, "interrupts are off");
        z.iff1 = true;
        assert_eq!(z.interrupt(), 13);
        assert_eq!((z.pc, z.rd16(z.sp)), (0x38, 0x800F));
    }
}
