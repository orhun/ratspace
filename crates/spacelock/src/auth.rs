use zeroize::Zeroize;

// Keep consecutive attempts on independent pages. munlock acts on whole
// pages, so the old attempt must not unpin the new input buffer.
#[repr(align(4096))]
struct Secret([u8; 512]);

unsafe extern "C" {
    fn spacelock_authenticate(password: *const libc::c_char) -> libc::c_int;
}

// One fixed allocation per attempt. Never grow, log or clone this buffer.
pub(super) struct Password {
    bytes: Box<Secret>,
    used: usize,
    overflow: usize,
}

impl Password {
    pub fn new() -> Self {
        let bytes = Box::new(Secret([0; 512]));
        // SAFETY: this allocation stays put until Drop. Some systems limit mlock.
        unsafe {
            // The input buffer is not the only copy during a PAM conversation.
            // Keep this display process out of core dumps, including on failure.
            libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
            libc::mlock(bytes.0.as_ptr().cast(), bytes.0.len());
        }
        Self {
            bytes,
            used: 0,
            overflow: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.used == 0
    }

    pub fn len(&self) -> usize {
        self.bytes.0[..self.used]
            .iter()
            .filter(|&&b| b & 0xc0 != 0x80)
            .count()
            + self.overflow
    }

    pub fn push(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        if self.overflow > 0 || self.used + ch.len_utf8() >= self.bytes.0.len() {
            self.overflow += 1;
            return;
        }
        self.used += ch.encode_utf8(&mut self.bytes.0[self.used..]).len();
    }

    pub fn pop(&mut self) {
        if self.overflow > 0 {
            self.overflow -= 1;
            return;
        }
        while self.used > 0 {
            self.used -= 1;
            let continuation = self.bytes.0[self.used] & 0xc0 == 0x80;
            self.bytes.0[self.used].zeroize();
            if !continuation {
                break;
            }
        }
    }

    pub fn clear(&mut self) {
        self.bytes.0.zeroize();
        self.used = 0;
        self.overflow = 0;
    }

    pub fn verify(&self) -> bool {
        // SAFETY: push reserves the last zero, pop clears every deleted byte,
        // and PAM only borrows this string for the duration of the call.
        self.overflow == 0
            && !self.is_empty()
            && unsafe { spacelock_authenticate(self.bytes.0.as_ptr().cast()) == 1 }
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        self.clear();
        // SAFETY: identical allocation and length as in new.
        unsafe {
            libc::munlock(self.bytes.0.as_ptr().cast(), self.bytes.0.len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_verify_a_truncated_prefix() {
        let mut secret = Password::new();
        for _ in 0..512 {
            secret.push('x');
        }
        assert!(!secret.verify());
        secret.pop();
        assert_eq!(secret.overflow, 0);
        secret.pop();
        assert_eq!(secret.bytes.0[510], 0);
        secret.clear();
        assert!(secret.bytes.0.iter().all(|b| *b == 0));
    }
}
