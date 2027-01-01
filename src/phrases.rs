//! Small fixed phrase checks that must work instantly and without asking a model.

fn clean(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// In English a phrase counts as whole words only: "no" is not in "now".
fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(clean).collect()
}

/// The whole utterance is a plain yes. Anything longer or mixed does not count.
pub fn is_confirm(utterance: &str) -> bool {
    let c = clean(utterance);
    if matches!(c.strip_prefix("yes").or(c.strip_prefix("ok")).unwrap_or(&c), "confirm" | "confirmed" | "iconfirm" | "confirmit") {
        return true;
    }
    let c = c.trim_start_matches(['嗯', '好', '对', '我', '是', '的']);
    c.strip_prefix("确认").is_some_and(|r| {
        matches!(r, "" | "确认" | "吧" | "了" | "好了" | "可以" | "没问题" | "发送" | "发吧" | "发" | "删除" | "删吧" | "提交" | "执行" | "操作")
    })
}

pub fn is_refusal(utterance: &str) -> bool {
    let c = clean(utterance);
    ["不确认", "别", "不要", "不用", "取消", "算了", "不行", "先不", "不发", "不删", "停"].iter().any(|p| c.contains(p)) || words(utterance).iter().any(|w| ["no", "nope", "not", "dont", "cancel", "stop"].contains(&w.as_str()))
}

/// The whole utterance only says the task is over.
pub fn is_finished(utterance: &str) -> bool {
    let c = clean(utterance);
    matches!(c.as_str(), "好了" | "可以了" | "行了" | "就这样" | "就这样吧" | "没事了" | "谢谢" | "好了谢谢" | "可以了谢谢" | "搞定" | "thanks" | "thankyou" | "okthanks" | "okthankyou" | "thatsall" | "thatsit")
}

/// The last sentence of what somebody said gives it up, puts it off or ends it: 算了, 等一下, 不用了, 好了谢谢. A long one says something else as well.
pub fn calls_off(words: &str) -> bool {
    let end = |c: char| "。！？.!?\n".contains(c);
    let last = words.trim_end().trim_end_matches(end).rsplit(end).next().unwrap_or("");
    let holds = ["等等", "等一下", "等下", "等会", "先等", "稍等"].iter().any(|p| last.contains(p)) || self::words(last).iter().any(|w| ["wait", "hold", "later"].contains(&w.as_str()));
    is_short(last) && (is_finished(last) || is_refusal(last) || holds)
}

/// Only the tail of a sentence, a sound or punctuation: whoever acted on the words before it was not too early.
pub fn is_tail(words: &str) -> bool {
    words.chars().filter(|c| c.is_alphanumeric()).all(|c| "吧了啊呢哦嗯呀嘛啦哈呃额".contains(c))
}

/// About as long as "刚才说的啥，再给我看一下" and no longer: whoever says so little hardly asks for two things at once. A character counts one,
/// a word in letters two.
pub fn is_short(words: &str) -> bool {
    length(words, 2) <= 12
}

/// How many characters, a word in letters counting as `word` of them.
fn length(words: &str, word: usize) -> usize {
    let (mut n, mut in_word) = (0, false);
    for c in words.chars() {
        let letter = c.is_alphanumeric() && c < '\u{2e80}';
        n += if letter { word * !in_word as usize } else { c.is_alphanumeric() as usize };
        in_word = letter;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_calls_it_off_or_puts_it_off() {
        for s in ["算了", "打开记事本。算了，不用了。", "等一下", "先等等。", "好了，谢谢。", "never mind, stop", "wait a moment"] {
            assert!(calls_off(s), "{s}");
        }
        for s in ["你好。", "打开记事本", "算了。打开画图吧。", "帮我看看这一页说了什么，别的先不要管，然后写成三条", "", "open the calculator"] {
            assert!(!calls_off(s), "{s}");
        }
    }

    #[test]
    fn a_long_sentence_may_ask_for_more_than_one_thing() {
        for s in ["刚才说的啥", "刚才说的啥，再给我看一下。", "刚才写的第 3 条是什么", "show me that again please", ""] {
            assert!(is_short(s), "{s}");
        }
        for s in ["写上刚才那条的编号，然后关掉", "这条跟刚才那条是一回事。回一句重复了，写上刚才那条的编号，然后关掉。", "write that number here and close it"] {
            assert!(!is_short(s), "{s}");
        }
    }

    #[test]
    fn confirm_is_strict() {
        for s in ["确认", "确认。", "嗯，确认", "我确认", "确认，确认", "好的，确认发送。"] {
            assert!(is_confirm(s), "{s}");
        }
        for s in ["不确认", "先别确认", "确认一下地址对不对", "你确认过了吗", "他说要确认", "好的", "", "确认不了"] {
            assert!(!is_confirm(s), "{s}");
        }
        for s in ["Confirm.", "Yes, confirm", "OK, confirm it.", "Confirmed"] {
            assert!(is_confirm(s), "{s}");
        }
        for s in ["Confirm the address first", "yes", "ok", "Don't confirm", "Did you confirm?"] {
            assert!(!is_confirm(s), "{s}");
        }
        assert!(is_refusal("No.") && is_refusal("Don't send it") && is_refusal("cancel that") && !is_refusal("Send it now") && !is_refusal("Confirm"));
        assert!(is_refusal("不确认") && is_refusal("算了吧") && !is_refusal("确认"));
    }

    #[test]
    fn finished_needs_the_whole_utterance() {
        assert!(is_finished("Thanks.") && is_finished("That's all") && !is_finished("Thanks, now open the mail"));
        assert!(is_finished("好了，谢谢。") && !is_finished("好了然后打开计算器"));
    }

    #[test]
    fn the_tail_of_a_sentence_says_nothing_new() {
        assert!(is_tail("") && is_tail(" ") && is_tail("。") && is_tail("吧。") && is_tail("了啊"));
        assert!(!is_tail("别") && !is_tail("吧，再打开") && !is_tail("ok"));
    }

}
