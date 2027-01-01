//! Why the model is asked. What is told with a question, what it may put off, and what its answer may do depend on that.

/// Every question has one of these. The name stands in the log, and scripts read it there: it stays as it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Reason {
    /// The user has said something.
    Speech,
    /// The same, while something else may be under way: a few more words.
    Meanwhile,
    /// There were new words while nothing could be asked.
    NewWords,
    /// A pause: a half sentence, a dictation or a risky request may be complete now.
    Silence,
    /// The user has said something new while a row of steps is being done, see `in_between`.
    Between,
    /// What was to be done has been done.
    NextStep,
    /// The screen the model wanted to wait for is there.
    Screen,
    /// The screen has changed since the question that is still open, see `beside`.
    Afresh,
    /// The step no longer fitted what is on the screen.
    Stale,
    /// The step could not be done.
    NotDone,
    /// The model gets to see earlier screens.
    LookedBack,
    /// The model gets to see a part of the screen enlarged.
    LookCloser,
    /// The model wanted to see the display it sees already.
    Switched,
    /// The model wanted to see a display that is not there.
    NoSuchScreen,
    /// The view has moved to another display.
    Display,
    /// A question without any sign of an answer for too long gets a twin.
    Hedge,
    /// The question before could not be answered.
    Retry,
    /// The user has said yes.
    Agreed,
    /// The model wants to wait for the user, who has said all of it and waits for the model.
    StopsShort,
    /// The user had taken over and has let go of mouse and keyboard again.
    HandsOff,
    /// A look at our own marks once they are finished. The answer to it may only draw, write and wipe: the user has the mouse.
    Review,
    /// The same after the user has done something while marks show what to do.
    Clicked,
    /// What a mark points at is no longer where it was.
    Lost,
    /// A look at texts that were meant to stay, some time after everything is done: does the user still need them?
    Tidy,
}

impl Reason {
    pub fn name(self) -> &'static str {
        match self {
            Self::Speech => "speech",
            Self::Meanwhile => "meanwhile",
            Self::NewWords => "new words",
            Self::Silence => "silence",
            Self::Between => "in between",
            Self::NextStep => "next step",
            Self::Screen => "screen",
            Self::Afresh => "afresh",
            Self::Stale => "stale",
            Self::NotDone => "not done",
            Self::LookedBack => "looked back",
            Self::LookCloser => "look closer",
            Self::Switched => "switched",
            Self::NoSuchScreen => "no such screen",
            Self::Display => "display",
            Self::Hedge => "hedge",
            Self::Retry => "retry",
            Self::Agreed => "confirmed",
            Self::StopsShort => "stops short",
            Self::HandsOff => "hands off",
            Self::Review => "review",
            Self::Clicked => "user clicked",
            Self::Lost => "target lost",
            Self::Tidy => "tidy up",
        }
    }

    /// Only looks after the marks.
    pub fn after_marks(self) -> bool {
        matches!(self, Self::Review | Self::Clicked | Self::Lost | Self::Tidy)
    }

    /// Somebody has spoken, and perhaps not to us, or not to the end.
    pub fn listens(self) -> bool {
        matches!(self, Self::Meanwhile | Self::Silence)
    }

    /// Follows at once from an answer whose last bytes may still be on their way.
    pub fn follows(self) -> bool {
        matches!(self, Self::StopsShort | Self::Between | Self::NextStep | Self::Stale | Self::LookedBack | Self::LookCloser | Self::Switched | Self::NoSuchScreen | Self::Display)
    }
}
