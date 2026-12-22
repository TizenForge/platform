use crate::Result;
use std::ffi::c_int;
use tizenforge_sys::Returned;

/// The result of a generated function, for function pointers and closures.
pub type Call<T> = std::result::Result<Returned<T>, tizenforge_sys::Error>;

/// Turns the result code of a Tizen function into a `Result`.
pub trait Code {
    /// Gives an error with the name of the function if it does not give 0, the result of a Tizen function without an error.
    fn code(self) -> Result<()>;

    /// Gives the value if it is above 0, for a function that gives an ID or a negative error.
    fn positive(self) -> Result<c_int>;

    /// Gives the value if it is 0 or above, for a function that gives a count of bytes or a negative error.
    fn count(self) -> Result<usize>;
}

impl Code for Returned<c_int> {
    fn code(self) -> Result<()> {
        match self.value {
            0 => Ok(()),
            code => Err(crate::call_error(self.function, code)),
        }
    }

    fn positive(self) -> Result<c_int> {
        match self.value {
            id if id > 0 => Ok(id),
            code => Err(crate::call_error(self.function, code)),
        }
    }

    fn count(self) -> Result<usize> {
        usize::try_from(self.value).map_err(|_| crate::call_error(self.function, self.value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_has_the_name_of_the_function() {
        assert!(Returned { function: "f", value: 0 }.code().is_ok());
        assert_eq!(Returned { function: "f", value: -13 }.code().unwrap_err().to_string(), crate::call_error("f", -13).to_string());
        assert_eq!(Returned { function: "f", value: 4 }.positive().unwrap(), 4);
        assert!(Returned { function: "f", value: 0 }.positive().is_err());
        assert_eq!(Returned { function: "f", value: 0 }.count().unwrap(), 0);
        assert!(Returned { function: "f", value: -5 }.count().is_err());
    }
}
