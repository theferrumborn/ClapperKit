// MT19937 with one-word array seeding to reproduce the authored wind and barley streams.
pub struct Noise {
    state: [u32; 624],
    index: usize,
}
impl Noise {
    pub fn new(seed: u32) -> Self {
        let mut state = [0_u32; 624];
        state[0] = 19650218;
        for i in 1..624 {
            let v = state[i - 1];
            state[i] = (v ^ (v >> 30))
                .wrapping_mul(1812433253)
                .wrapping_add(i as u32);
        }
        let mut i = 1;
        for (round, n) in [624, 623].into_iter().enumerate() {
            for _ in 0..n {
                let v = state[i - 1];
                let factor = if round == 0 { 1664525 } else { 1566083941 };
                let mixed = state[i] ^ (v ^ (v >> 30)).wrapping_mul(factor);
                state[i] = if round == 0 {
                    mixed.wrapping_add(seed)
                } else {
                    mixed.wrapping_sub(i as u32)
                };
                i += 1;
                if i == 624 {
                    state[0] = state[623];
                    i = 1;
                }
            }
        }
        state[0] = 0x80000000;
        Self { state, index: 624 }
    }
    pub fn word(&mut self) -> u32 {
        if self.index == 624 {
            for i in 0..624 {
                let v = (self.state[i] & 0x80000000) | (self.state[(i + 1) % 624] & 0x7fffffff);
                self.state[i] = self.state[(i + 397) % 624]
                    ^ (v >> 1)
                    ^ if v & 1 == 1 { 0x9908b0df } else { 0 };
            }
            self.index = 0;
        }
        let mut v = self.state[self.index];
        self.index += 1;
        v ^= v >> 11;
        v ^= (v << 7) & 0x9d2c5680;
        v ^= (v << 15) & 0xefc60000;
        v ^ (v >> 18)
    }
}
