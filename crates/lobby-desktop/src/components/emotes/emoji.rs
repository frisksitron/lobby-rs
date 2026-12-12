//! Common Unicode emoji catalog for the unified emoji and 7TV emote picker.

/// One searchable Unicode emoji.
#[derive(Debug, Clone, Copy)]
pub struct EmojiEntry {
    pub glyph: &'static str,
    pub name: &'static str,
    pub keywords: &'static str,
}

impl EmojiEntry {
    pub fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        if self.glyph.contains(query) {
            return true;
        }
        let name = self.name.to_lowercase();
        let keywords = self.keywords.to_lowercase();
        query
            .split_whitespace()
            .all(|term| name.contains(term) || keywords.contains(term))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmojiCategory {
    Smileys,
    Gestures,
    Hearts,
    Objects,
    Nature,
}

impl EmojiCategory {
    pub const ALL: [Self; 5] = [
        Self::Smileys,
        Self::Gestures,
        Self::Hearts,
        Self::Objects,
        Self::Nature,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Smileys => "smileys",
            Self::Gestures => "gestures",
            Self::Hearts => "hearts",
            Self::Objects => "objects",
            Self::Nature => "nature",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Smileys => "Smileys & faces",
            Self::Gestures => "Gestures & people",
            Self::Hearts => "Hearts & symbols",
            Self::Objects => "Celebration & objects",
            Self::Nature => "Animals & nature",
        }
    }

    pub const fn tab_glyph(self) -> &'static str {
        match self {
            Self::Smileys => "😀",
            Self::Gestures => "👋",
            Self::Hearts => "❤️",
            Self::Objects => "🎉",
            Self::Nature => "🐶",
        }
    }

    pub const fn entries(self) -> &'static [EmojiEntry] {
        match self {
            Self::Smileys => SMILEYS,
            Self::Gestures => GESTURES,
            Self::Hearts => HEARTS,
            Self::Objects => OBJECTS,
            Self::Nature => NATURE,
        }
    }
}

const fn e(glyph: &'static str, name: &'static str, keywords: &'static str) -> EmojiEntry {
    EmojiEntry {
        glyph,
        name,
        keywords,
    }
}

const SMILEYS: &[EmojiEntry] = &[
    e("😀", "Grinning face", "smile happy grin joy"),
    e("😃", "Grinning face with big eyes", "smile happy joy"),
    e("😄", "Grinning face with smiling eyes", "smile happy laugh"),
    e("😁", "Beaming face", "grin smile teeth happy"),
    e("😆", "Grinning squinting face", "laugh haha xd"),
    e(
        "😅",
        "Grinning face with sweat",
        "nervous relief laugh phew",
    ),
    e("🤣", "Rolling on the floor laughing", "rofl lmao lol haha"),
    e("😂", "Face with tears of joy", "lol lmao cry laugh funny"),
    e("🙂", "Slightly smiling face", "smile ok fine"),
    e("🙃", "Upside-down face", "silly sarcasm ironic"),
    e("🫠", "Melting face", "melt hot embarrassed cringe"),
    e("😉", "Winking face", "wink flirt joke"),
    e(
        "😊",
        "Smiling face with smiling eyes",
        "blush warm happy cute",
    ),
    e("😇", "Smiling face with halo", "angel innocent blessed"),
    e("🥰", "Smiling face with hearts", "love adore crush warm"),
    e("😍", "Heart eyes", "love crush adore amazing"),
    e("🤩", "Star-struck", "wow amazed excited star"),
    e("😘", "Face blowing a kiss", "kiss love flirt"),
    e("😋", "Face savoring food", "yum delicious tasty"),
    e("😛", "Face with tongue", "playful silly blep"),
    e("😜", "Winking face with tongue", "crazy playful joke"),
    e("🤪", "Zany face", "goofy wild silly"),
    e("😝", "Squinting face with tongue", "silly prank playful"),
    e("🤑", "Money-mouth face", "rich cash dollar money"),
    e("🤗", "Hugging face", "hug warm embrace"),
    e("🤭", "Face with hand over mouth", "oops giggle secret"),
    e(
        "🫢",
        "Face with open eyes and hand over mouth",
        "gasp shock omg",
    ),
    e("🤫", "Shushing face", "quiet shh secret hush"),
    e("🤔", "Thinking face", "hmm wonder think consider"),
    e("🫡", "Saluting face", "salute respect o7 yes sir"),
    e("🤐", "Zipper-mouth face", "quiet secret shut"),
    e("🤨", "Face with raised eyebrow", "skeptical sus doubt"),
    e("😐", "Neutral face", "meh blank poker"),
    e("😑", "Expressionless face", "blank unimpressed flat"),
    e("😶", "Face without mouth", "speechless silent quiet"),
    e("😏", "Smirking face", "smug sly flirt"),
    e("😒", "Unamused face", "annoyed side-eye meh"),
    e("🙄", "Face with rolling eyes", "eyeroll whatever annoyed"),
    e("😬", "Grimacing face", "awkward yikes cringe eek"),
    e("😮‍💨", "Face exhaling", "sigh relief phew tired"),
    e("😌", "Relieved face", "calm peaceful content"),
    e("😔", "Pensive face", "sad sorry down"),
    e("😪", "Sleepy face", "tired drowsy"),
    e("🤤", "Drooling face", "hungry want delicious"),
    e("😴", "Sleeping face", "sleep zzz tired nap"),
    e("😷", "Face with medical mask", "sick ill mask"),
    e("🤒", "Face with thermometer", "sick fever ill"),
    e("🤕", "Face with head-bandage", "hurt injured ouch"),
    e("🤢", "Nauseated face", "sick gross ew"),
    e("🤮", "Face vomiting", "sick puke gross"),
    e("🥵", "Hot face", "heat sweat spicy"),
    e("🥶", "Cold face", "freezing ice chilly"),
    e("🥴", "Woozy face", "dizzy tipsy drunk"),
    e("😵", "Face with crossed-out eyes", "dizzy knocked out dead"),
    e("🤯", "Exploding head", "mind blown shocked wow"),
    e("🤠", "Cowboy hat face", "yeehaw western howdy"),
    e("🥳", "Partying face", "party celebrate birthday congrats"),
    e("🥸", "Disguised face", "incognito glasses mustache"),
    e("😎", "Smiling face with sunglasses", "cool awesome chill"),
    e("🤓", "Nerd face", "geek smart glasses"),
    e("🧐", "Face with monocle", "inspect classy hmm"),
    e("😕", "Confused face", "puzzled unsure huh"),
    e("🫤", "Face with diagonal mouth", "unsure skeptical meh"),
    e("😟", "Worried face", "anxious concern nervous"),
    e("😮", "Face with open mouth", "wow surprised oh"),
    e("😲", "Astonished face", "shocked gasp omg"),
    e("😳", "Flushed face", "embarrassed blush shy"),
    e("🥺", "Pleading face", "please puppy eyes beg"),
    e("🥹", "Face holding back tears", "touched proud emotional"),
    e("😨", "Fearful face", "scared afraid shock"),
    e("😰", "Anxious face with sweat", "nervous worried stress"),
    e("😢", "Crying face", "sad tear cry"),
    e("😭", "Loudly crying face", "sob bawling sad laugh"),
    e("😱", "Face screaming in fear", "omg panic horror shock"),
    e("😞", "Disappointed face", "sad letdown sorry"),
    e("😓", "Downcast face with sweat", "stressed tired hard"),
    e("😩", "Weary face", "exhausted tired ugh"),
    e("😫", "Tired face", "exhausted fed up"),
    e("🥱", "Yawning face", "bored sleepy tired"),
    e("😤", "Face with steam from nose", "frustrated proud hmph"),
    e("😡", "Enraged face", "angry mad furious"),
    e("😠", "Angry face", "mad annoyed grumpy"),
    e("🤬", "Face with symbols on mouth", "cursing swear furious"),
    e("😈", "Smiling face with horns", "devil mischievous evil"),
    e("💀", "Skull", "dead lmao rip skeleton"),
    e("☠️", "Skull and crossbones", "danger pirate dead"),
    e("💩", "Pile of poo", "poop crap silly"),
    e("🤡", "Clown face", "clown fool silly joke"),
    e("👻", "Ghost", "boo spooky halloween"),
    e("👽", "Alien", "ufo space extraterrestrial"),
    e("🤖", "Robot", "bot ai machine"),
];

const GESTURES: &[EmojiEntry] = &[
    e("👍", "Thumbs up", "yes ok good like approve +1"),
    e("👎", "Thumbs down", "no bad dislike -1"),
    e("👋", "Waving hand", "hello hi bye wave"),
    e("🤚", "Raised back of hand", "stop wait hand"),
    e("✋", "Raised hand", "stop high five halt"),
    e("👌", "OK hand", "ok nice perfect chef"),
    e("🤌", "Pinched fingers", "italian chef kiss what"),
    e("✌️", "Victory hand", "peace two gg"),
    e("🤞", "Crossed fingers", "luck hope fingers crossed"),
    e("🤟", "Love-you gesture", "love rock"),
    e("🤘", "Sign of the horns", "rock metal awesome"),
    e("🤙", "Call me hand", "shaka chill hang loose"),
    e("👈", "Backhand index pointing left", "left point"),
    e("👉", "Backhand index pointing right", "right point"),
    e("👆", "Backhand index pointing up", "up point above"),
    e("👇", "Backhand index pointing down", "down point below"),
    e("☝️", "Index pointing up", "actually one wait"),
    e("✊", "Raised fist", "solidarity power punch"),
    e("👊", "Oncoming fist", "fist bump bro punch"),
    e("👏", "Clapping hands", "clap applause bravo congrats"),
    e("🙌", "Raising hands", "hooray praise celebrate yay"),
    e("🫶", "Heart hands", "love appreciate thanks"),
    e("🤝", "Handshake", "deal agree thanks"),
    e("🙏", "Folded hands", "please thanks pray grateful"),
    e("💪", "Flexed biceps", "strong muscle gym power"),
    e("🧠", "Brain", "smart big brain think"),
    e("👀", "Eyes", "look watch peek see sus"),
    e("👁️", "Eye", "look see watch"),
    e("🗣️", "Speaking head", "talk shout voice"),
    e("🫂", "People hugging", "hug comfort friend"),
    e("🤷", "Person shrugging", "shrug idk dunno whatever"),
    e("🤦", "Person facepalming", "facepalm duh sigh"),
];

const HEARTS: &[EmojiEntry] = &[
    e("❤️", "Red heart", "love like heart"),
    e("🧡", "Orange heart", "love heart orange"),
    e("💛", "Yellow heart", "love heart yellow friend"),
    e("💚", "Green heart", "love heart green"),
    e("💙", "Blue heart", "love heart blue"),
    e("💜", "Purple heart", "love heart purple"),
    e("🖤", "Black heart", "love heart black dark"),
    e("🤍", "White heart", "love heart white pure"),
    e("🤎", "Brown heart", "love heart brown"),
    e("💔", "Broken heart", "sad heartbreak"),
    e("❤️‍🔥", "Heart on fire", "passion love lit"),
    e("💕", "Two hearts", "love cute"),
    e("💖", "Sparkling heart", "love shine"),
    e("💯", "Hundred points", "100 perfect facts agree"),
    e("🔥", "Fire", "hot lit flame awesome"),
    e("✨", "Sparkles", "magic shiny clean new"),
    e("⭐", "Star", "favorite rating gold"),
    e("🌟", "Glowing star", "shine bright star"),
    e("⚡", "High voltage", "fast zap lightning energy"),
    e("💥", "Collision", "boom bang crash"),
    e("💫", "Dizzy", "star sparkle"),
    e("💤", "Zzz", "sleep bored tired"),
    e("💢", "Anger symbol", "mad annoyed"),
    e("✅", "Check mark button", "yes done ok pass"),
    e("❌", "Cross mark", "no wrong cancel fail"),
    e("❓", "Red question mark", "question what why"),
    e("❗", "Red exclamation mark", "alert important wow"),
    e("‼️", "Double exclamation mark", "urgent shock"),
    e("🎵", "Musical note", "music song"),
    e("🎶", "Musical notes", "music song jam"),
    e("☀️", "Sun", "sunny bright morning"),
    e("🌙", "Crescent moon", "night sleep moon"),
    e("🌈", "Rainbow", "color pride sky"),
];

const OBJECTS: &[EmojiEntry] = &[
    e("🎉", "Party popper", "party congrats celebrate tada"),
    e("🎊", "Confetti ball", "party celebrate"),
    e("🎈", "Balloon", "party birthday"),
    e("🎂", "Birthday cake", "birthday party cake"),
    e("🎁", "Wrapped gift", "present birthday gift"),
    e("🏆", "Trophy", "win champion award first"),
    e("🥇", "First place medal", "gold win number one"),
    e("🎯", "Bullseye", "target hit accurate"),
    e("🎮", "Video game", "gaming controller play"),
    e("🎲", "Game die", "dice random roll"),
    e("🎬", "Clapper board", "movie film watch"),
    e("🎧", "Headphone", "music listen audio"),
    e("🎤", "Microphone", "voice sing podcast"),
    e("🎸", "Guitar", "music rock"),
    e("☕", "Hot beverage", "coffee tea morning"),
    e("🍺", "Beer mug", "drink beer cheers"),
    e("🍻", "Clinking beer mugs", "cheers drinks party"),
    e("🥂", "Clinking glasses", "cheers toast champagne"),
    e("🍷", "Wine glass", "drink wine"),
    e("🍕", "Pizza", "food slice dinner"),
    e("🍔", "Hamburger", "food burger lunch"),
    e("🍟", "French fries", "food snack"),
    e("🌮", "Taco", "food mexican"),
    e("🍣", "Sushi", "food japanese"),
    e("🍜", "Steaming bowl", "ramen noodles soup food"),
    e("🍩", "Doughnut", "donut sweet dessert"),
    e("🍪", "Cookie", "sweet snack dessert"),
    e("🍰", "Shortcake", "cake sweet dessert"),
    e("🚀", "Rocket", "launch ship fast space"),
    e("✈️", "Airplane", "travel flight trip"),
    e("🚗", "Automobile", "car drive road"),
    e("🏠", "House", "home"),
    e("💻", "Laptop", "code computer work dev"),
    e("📱", "Mobile phone", "phone call mobile"),
    e("📷", "Camera", "photo picture"),
    e("💡", "Light bulb", "idea tip bright"),
    e("🔑", "Key", "access unlock secret"),
    e("🔒", "Locked", "secure private lock"),
    e("📌", "Pushpin", "pin note save"),
    e("📝", "Memo", "note write edit"),
    e("📚", "Books", "read study docs"),
    e("💰", "Money bag", "cash rich dollar"),
    e("💎", "Gem stone", "diamond jewel"),
    e("⏰", "Alarm clock", "time wake reminder"),
    e("⏳", "Hourglass", "wait loading time"),
    e("🔔", "Bell", "notify alert ping"),
    e("📣", "Megaphone", "announce news shout"),
];

const NATURE: &[EmojiEntry] = &[
    e("🐶", "Dog face", "puppy pet cute dog"),
    e("🐱", "Cat face", "kitty pet cute cat"),
    e("🦊", "Fox", "animal clever"),
    e("🐻", "Bear", "animal teddy"),
    e("🐼", "Panda", "animal cute"),
    e("🐨", "Koala", "animal australia"),
    e("🐯", "Tiger face", "animal cat"),
    e("🦁", "Lion", "animal king"),
    e("🐸", "Frog", "pepe animal ribbit"),
    e("🐵", "Monkey face", "animal silly"),
    e("🐔", "Chicken", "bird farm"),
    e("🐧", "Penguin", "linux bird cold"),
    e("🦆", "Duck", "bird quack"),
    e("🦅", "Eagle", "bird fly"),
    e("🦉", "Owl", "night bird wise"),
    e("🐺", "Wolf", "animal howl"),
    e("🦄", "Unicorn", "magic horse rare"),
    e("🐝", "Honeybee", "bee bug buzz"),
    e("🦋", "Butterfly", "bug pretty"),
    e("🐢", "Turtle", "slow animal"),
    e("🐍", "Snake", "python reptile"),
    e("🦖", "T-Rex", "dinosaur rawr"),
    e("🐙", "Octopus", "ocean sea"),
    e("🐬", "Dolphin", "ocean sea"),
    e("🐳", "Spouting whale", "ocean docker sea"),
    e("🦈", "Shark", "ocean sea"),
    e("🌸", "Cherry blossom", "flower spring pink"),
    e("🌹", "Rose", "flower romance"),
    e("🌻", "Sunflower", "flower summer"),
    e("🍀", "Four leaf clover", "luck irish green"),
    e("🌲", "Evergreen tree", "forest pine nature"),
    e("🌵", "Cactus", "desert plant"),
    e("🍄", "Mushroom", "shroom fungus"),
    e("🌍", "Globe", "world earth planet"),
];
