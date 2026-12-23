# Changelog

Release notes for the KFIRE desktop client.

The section matching the tag being built becomes the body of the GitHub
Release, so every version MUST have its own section here before it is tagged.
The release build fails when one is missing, which is deliberate: publishing a
version under the previous one's notes has already happened once.

## 0.10.2

- **New games are detected within a minute.** The client used to download
  the list of detectable games once a day, even across restarts: a game added
  on the server (Droidarium, for instance) stayed undetected for up to 24
  hours. The server now announces a version of its list, and the client
  downloads it again only when that version changes, on connecting or at a
  random moment of the minute after the server announces a change. No extra
  request otherwise; the 24 hour refresh stays for older servers.

## 0.10.1

### Appel d'Alliance 1.0.2

- **Minimap button on the edge.** It sat inside the larger minimap of the
  current client; it now follows the minimap's size. When another addon
  provides LibDBIcon, the button registers there, so button bags (Minimap
  Button Bag, MinimapButtonButton) collect it like any other.
- **The welcome window waits.** It no longer opens over the resurrection
  window: it waits until you are alive, out of combat and no game popup is
  open, sits below the game's dialogs and has a *Plus tard* button.
- The chat filter that hides coded messages is only set when the game forces
  messages through the channel as text (option B).

## 0.10.0

### Guild raids in game

- **KFIRE Guilde 0.3.0.** For members of kfire.guilde-ke.fr, the raids of the
  guild site (www.guilde-ke.fr) show up in game: the Events page gets a *Raids
  de la guilde* view with the date, the instance, the leader, how full each
  role is and who signed up. Type `/ke raids`.
- **Sign up from the game.** Pick a spec of your character's class, then
  Inscrit, Remplaçant, Retard, Peut-être, Absent or Me retirer. Your choice
  shows at once, and the client sends it to the site the next time the game
  saves its data (a `/reload` or logging out). A change made since on the site
  or on Discord wins over an older click in game.
- The client fetches the raid list at start, every 15 minutes and right after
  sending sign-ups. The game reads it when the interface loads (login or
  `/reload`). *Lien du raid* shows the raid's address, ready to copy.
- Members of other KFIRE servers see no change.

## 0.9.2

### Fixes and a logs button

- **KFIRE Guilde 0.2.1.** The profile form (`/ke profil`) refused a main
  character with a space in its name, while WoW: Forever allows two-word
  names. It now accepts them.
- **Open the logs folder.** Settings has a new *Logs* section: one click opens
  the folder holding `KFIRE.log`, to send it along when something goes wrong.
- The KFIRE presence addon declares the current retail interface (12.1.7), so
  WoW no longer lists it as out of date.
- First version delivered by the automatic update: clients in 0.9.1 install it
  on their own, once the game is closed.

## 0.9.1

### KFIRE now updates itself

- **Automatic updates.** A minute after it starts, then every 6 hours while
  it stays open, the client checks for a new version, downloads it, checks its
  signature, installs it and restarts. It never does this in the middle of a
  game: it waits until the game is closed. On Windows a small progress window
  shows up for a few seconds.
- **This is the last version to install by hand.** Clients older than 0.9.1
  cannot update themselves: download this one once, the next ones will come
  on their own.
- On Linux, only the AppImage updates itself. The .deb and .rpm packages keep
  showing a link to the new version, as before.
- The "up to date" notice in the footer no longer stays stale for hours when
  a new version comes out while KFIRE is open.

## 0.9.0

### Two guild addons for WoW: Forever

The World of Warcraft tab gets two new checkboxes, both on by default. They
only apply to Forever, and only while the KFire addon itself is on.

- **KFIRE Guilde**, the Knights of Eternity guild addon: guild page and
  profiles, requests and crafting, events and presence stats, shared quests.
  Type `/ke` in game. The client offers your KFIRE username as your in-game
  pseudo, and sends your guild's roster, profiles, professions and presence
  to KFIRE with your time played.
- **Appel d'Alliance**, the group calls shared with Les Cassos de la Lumière,
  Alliance only: every group request becomes a sound and a small window with
  an "Interested" button. Type `/alliance` in game. Nothing leaves the game.

The client installs both addons and keeps them up to date. A copy you
installed yourself is never touched: delete its folder, game closed, to hand
it over to KFIRE.

## 0.8.2

### World of Warcraft: Forever gets the addon

Since its release, WoW Forever installs in its own `_forever_` folder, under a
new product name. The client still looked for it where it lived during its
beta, so it skipped Forever entirely: no KFire addon there, and no /played
recorded for your Forever characters. It now finds Forever, installs the addon
in it and sends its playtime to your server's World of Warcraft: Forever page.

Detection itself is fixed on the server side, no update needed for that:
Forever and Retail both run Wow.exe, and a Forever session used to be counted
as Retail.

## 0.8.1

### World of Warcraft: a damaged record no longer inflates your hours

One member's playtime file was altered on disk after the addon wrote it: two
digits appended to a character's /played, then moved to another character,
which turned twelve days into more than three years. The addon now signs each
record with a small checksum, and the client leaves out any record that no
longer matches it instead of sending it. Your server also refuses a /played
that grows faster than time passes, and corrects a total that was inflated.

The addon updates itself the next time the client starts; records written by
the previous version are still read as before.

## 0.8.0

### Your World of Warcraft playtime, at last

Blizzard publishes your playtime nowhere, for none of its games. The game
itself knows each character's /played, though. The new World of Warcraft tab
installs a small addon, KFire, in every edition of the game it finds: Retail,
Classic, Forever, and the Project Ascension client too. The addon records each
character's /played when you log in, without printing anything in your chat,
and the game saves it when you log out cleanly. Type /kfire in game to check it
works.

What the addon records is sent to your server when the game closes, and at the
client's start for anything recorded meanwhile: each character's time played,
level, class and realm, nothing else. Your server adds it up per edition, shows
each character's /played on your World of Warcraft page, and keeps counting
your sessions on top. The same list is never sent twice. Your server must be up
to date for the hours to appear; an older one simply ignores them.

The client keeps the addon up to date after every game update, never touches an
addon it did not install, and removes it when you turn it off. It is off until
you turn it on.

### Rocket League: Hoops and Dropshot

The game does not say which playlist you are in, but it does say which arena,
and Hoops and Dropshot have arenas of their own. Your matches now read "2v2 ·
Hoops" when your server is up to date. Ranked and casual still look the same:
nothing the game sends tells them apart.

## 0.8.0-beta.3

### World of Warcraft: your playtime reaches KFIRE

What the KFire addon records is now sent to your server when the game closes,
and at the client's start for anything recorded meanwhile: each character's
time played, level, class and realm, nothing else. Your server adds it up per
edition (Retail, Classic, Forever, Ascension), shows each character's /played
on your World of Warcraft page, and keeps counting your sessions on top. The
World of Warcraft tab shows how many characters the addon recorded.

The same list is never sent twice. Your server must be up to date for the hours
to appear; an older one simply ignores them.

### Ascension: the addon records your characters

On Project Ascension the addon read your /played but stopped with a Lua error
and saved nothing: Ascension's copy of a modern realm function is broken. The
addon now works around it and records your characters there too.

## 0.8.0-beta.2

### World of Warcraft: a fix for Ascension, and a /kfire that explains itself

On Project Ascension the addon read your /played but saved no character. This
version fixes the most likely cause, and /kfire now says more: the character
and realm it sees, whether it asked the game for your playtime, and the last
error it met instead of keeping it to itself.

### Rocket League: Hoops and Dropshot

The game does not say which playlist you are in, but it does say which arena,
and Hoops and Dropshot have arenas of their own. Your matches now read "2v2 ·
Hoops" when your server is up to date. Ranked and casual still look the same:
nothing the game sends tells them apart.

## 0.8.0-beta.1

### Your World of Warcraft playtime, through an addon (beta)

Blizzard publishes your playtime nowhere: not for World of Warcraft, not for
any of its games. The game itself knows each character's /played, though. This
version adds a World of Warcraft tab that installs a small addon, KFire, in
every edition of the game it finds: Retail, Classic and Forever, and the
Project Ascension client too. The addon records each character's /played when
you log in, without printing anything in your chat, and the game saves it when
you log out. Type /kfire in game to check it works.

The client keeps the addon up to date after every game update, never touches an
addon it did not install, and removes it when you turn it off. It is off until
you turn it on.

This beta only installs the addon: nothing is sent to your server yet. Sending
your playtime comes in the next version.

## 0.7.1

### Your Battlegrounds rating, from Hearthstone Deck Tracker

Hearthstone does not write your Battlegrounds rating in its logs. Hearthstone
Deck Tracker, which many players already use, does keep it. If it is installed,
the Hearthstone tab now offers to read your rating from it after each solo
Battlegrounds game, and to send it along with the match. It is off until you
turn it on.

Only your rating before and after the game is read and sent. Everything else
Hearthstone Deck Tracker records stays on your computer.

Hearthstone Deck Tracker saves a game only when you leave the end screen, so the
game is sent once you are back in the lobby, and the client waits up to ten
minutes for it. The match itself is saved the moment it ends: closing KFIRE
right after a game never loses it. When no rating could be found, the match is
sent without it and the Hearthstone tab says so.

### The full Rocket League scoreboard

At the end of a match, the client now also sends the other players' numbers:
score, goals, assists, saves, shots, and whether they left before the end. Their
names never leave your computer. On the portal, a match unfolds into the
scoreboard of both teams, with guild members named and everyone else shown as
a teammate or an opponent. When several members played the same match, the
recap shows it once.

### Open the portal from the tray

Each linked server's menu in the tray now starts with "Open the portal", which
opens the server's website in your browser.

### Launch at login survives updates

Installing a new version used to remove KFIRE from the programs started with
your computer, every time. KFIRE now remembers your choice and puts it back
after an update.

It is turned back on once for everyone with this version, because KFIRE cannot
tell an update apart from a choice you made. If you had turned it off on
purpose, turn it off again in Settings: from then on your choice is kept.

## 0.7.1-beta.2

Test build of 0.7.1, not offered by the update indicator.

### The full Rocket League scoreboard

At the end of a match, the client now also sends the other players' numbers:
score, goals, assists, saves, shots, and whether they left before the end. Their
names never leave your computer. On the portal, a match unfolds into the
scoreboard of both teams, with guild members named and everyone else shown as
a teammate or an opponent. When several members played the same match, the
recap shows it once.

### Your Battlegrounds rating is no longer lost on the end screen

Hearthstone Deck Tracker saves a game only when you leave the end screen. The
client gave up after 30 seconds, so staying to watch the end of the lobby lost
your rating. It now waits up to ten minutes: the game is sent once you are back
in the lobby.

Includes everything in 0.7.1-beta.1.

## 0.7.1-beta.1

Test build of 0.7.1, not offered by the update indicator.

### Your Battlegrounds rating, from Hearthstone Deck Tracker

Hearthstone does not write your Battlegrounds rating in its logs. Hearthstone
Deck Tracker, which many players already use, does keep it. If it is installed,
the Hearthstone tab now offers to read your rating from it after each solo
Battlegrounds game, and to send it along with the match. It is off until you
turn it on.

Only your rating before and after the game is read and sent. Everything else
Hearthstone Deck Tracker records stays on your computer.

The match itself is saved the moment it ends, so closing KFIRE right after a
game never loses it. When no rating could be found, usually because Hearthstone
Deck Tracker was not running, the match is sent without it and the Hearthstone
tab says so.

### Launch at login survives updates

Installing a new version used to remove KFIRE from the programs started with
your computer, every time. KFIRE now remembers your choice and puts it back
after an update.

It is turned back on once for everyone with this version, because KFIRE cannot
tell an update apart from a choice you made. If you had turned it off on
purpose, turn it off again in Settings: from then on your choice is kept.

## 0.7.0

### A window that fits without scrolling

The client window no longer stacks everything in one long page. A column of
icons on the left gives each part its own tab: Home, one tab per tracked game
(Hearthstone, Rocket League, League of Legends) and Settings.

Each game icon carries a small dot: green when its tracking is on, orange when
something is missing for it to work (a folder not found, an in-game name not
filled in, a last match that matched nobody), grey when it is off. You see at a
glance which game needs attention.

A game's tab shows a single switch to turn its tracking on or off, the list of
what is sent to the server, what never leaves your computer, and your last
recorded match. The exact file KFIRE writes and its content are still there,
folded under "Technical details".

The window remembers the last tab you opened, and it now speaks French or
English, following your system's language.

## 0.6.2

### The client no longer forgets its server

Some members found their client back on the first screen, with an empty
server address, as if it had never been set up, and the games they played in
the meantime were not counted.

The client renews its session with the server every time it reconnects. Until
now, any error in that exchange was read as "this device's session is over",
and the client dropped the link along with the server address. But a server
that is restarting, for example during an update, briefly answers with an
error too. A client that reconnected at that exact moment unlinked itself.

Only a real refusal ends the link now: a session the server no longer knows,
or a banned account. Any other error, like a server that is restarting or busy,
or a page served by a proxy in front of it, is retried until the server
answers again, like a network outage.

When a session does end for real, the link form now opens with the server
address already filled in and says the session expired, so linking again
takes one click.

## 0.6.1

Two corrections on Hearthstone, both reported by a beta tester and both visible
on the portal.

### The number of turns was doubled

A Battlegrounds game that stopped at turn 18 was recorded, and shown live, as
36 turns. The client was reading the counter Hearthstone keeps on the game
itself, which in Battlegrounds ticks once for the recruit phase and once for
the combat: exactly twice the turn you see on screen. It now reads the counter
carried by your own player, which is the turn you played.

Matches already recorded keep the doubled number they were sent with: a client
cannot reach back into a server's history. An admin who wants the past corrected
can halve the turn count of past Battlegrounds rows, which is exact rather than
approximate since the old value was always exactly twice the real one.

If Hearthstone never writes that counter, a match is now sent with no turn count
at all rather than with a doubled one.

### Winning a Battlegrounds lobby was recorded as a second place

A top 1 came out as a top 2. Hearthstone only writes your leaderboard position
when an opponent dies, and never writes a 1 for the last player standing, so
the last position the log held was 2. A won Battlegrounds lobby is a first
place by definition, so a win is now recorded as first, live and at the end of
the match. Any other finish keeps the position the game gives. Battlegrounds wins
already stored keep their wrong position until an admin corrects them.

## 0.6.0

Coming from 0.5.0, which added Hearthstone match recording, this version brings
two things: Rocket League, and a live view of what the guild is playing right
now.

### Rocket League matches

KFIRE records your Rocket League matches. The game has no player API, so the
client reads the statistics socket the game opens on your own machine, and sends
nothing but a summary: the result, both team scores, and your own goals,
assists, saves, shots, score and demolitions.

The game only opens that socket if it is told to, so the client writes one block
into a file in the install directory. It shows you the exact path and the exact
contents before you agree, and turning tracking off takes the block back out.
**The game only reads that file when it starts**, so restart Rocket League after
enabling it.

Rocket League does not say which player in a match is you, so you type your
in-game name in the settings. That name never leaves your machine: it only picks
your row out of the scoresheet. If it matches nobody, the settings screen lists
the names the game actually used, so you can copy the right one.

### Your game in progress, on the portal

The portal has a **Live games** page showing what the guild is playing right
now, and this version feeds it for three games.

**Rocket League**: both scores, the clock, and your own statistics, refreshed
twice a second.

**Hearthstone**: the mode, the current turn, and your placement in Battlegrounds.
It refreshes every five seconds, which is how often the game's log is re-read.

**League of Legends**: your champion, level, KDA, creep score, gold and game
time, read from the API the game opens on your own computer while you play.
**Nothing to configure** for this one: the game says which player you are, so
there is no name to type. Turn it on in the settings.

None of this is ever stored. It is broadcast while you play and forgotten.

### What never leaves your machine

The same rule as Hearthstone in 0.5.0, now across four games.

Rocket League's scoresheet names every team-mate and opponent. League's API names
all ten players, with their teams and items. Hearthstone's log carries your
opponent's name and every card played. **None of it leaves your computer**, not
even to be displayed, and the server has no column able to hold a name.

Your own name does not leave either. It is used locally, and only to find your
own row.

Each game carries a test that pins the exact list of fields allowed out, so that
list cannot grow by accident.

Rocket League and Hearthstone are Windows and macOS only, neither having a
native Linux client.

## 0.6.0-beta.5

**Still a beta of 0.6.0.** Published as a pre-release, so the update indicator
in everybody else's client keeps pointing at 0.5.0.

### Rocket League matches that were never played

More than half the matches this client reported had never happened. The game
signals the end of a match TWICE, as `MatchEnded` and again as
`MatchDestroyed`, and it keeps sending state frames in between for the
end-of-match screen. This client built a match out of those frames, with the
same statistics as the real one and a clock restarted from zero, which is why
they all lasted well under a minute.

Of the fifteen matches stored on the server, eight were such ghosts. Only two
were duplicates of a real match; the other six arrived alone, because the real
report never made it, so nothing could have flagged them. They went straight
into your averages. Those rows have been removed.

A match can now only begin on an opening event, never on a state frame.

### The portal was not told a match had ended

The end of a live match was never announced: the server only found out when its
own timer expired the state, so a frozen score sat on the guild's live page for
up to fifteen seconds after the final whistle. It is announced now.

### Hearthstone on the live page

Your game in progress now appears on the portal's live page: the mode, the
current turn, and your placement in Battlegrounds.

Nothing else leaves this machine. The Hearthstone log carries your BattleTag,
your opponent's name and every card played; the portal receives three numbers
and the mode, and a test fails if that list ever grows.

The card refreshes every five seconds, which is how often the log is re-read.

### League of Legends on the live page

While you are in a game, League exposes an API on this computer. KFIRE reads it
and shows your champion, level, KDA, creep score, gold and game time on the
portal's live page.

**Nothing to configure**: the game itself says which player you are, so unlike
Rocket League there is no name to type and none to get wrong. Turn it on in the
settings.

That API names all ten players in the game, with their teams and items. None of
that leaves this machine; your own name does not either, it is only used here to
find your row among the ten.

Outside a game the API does not exist, and that is the normal state, not an
error.

## 0.6.0-beta.3

**Still a beta of 0.6.0, for one tester.** Published as a pre-release, so the
update indicator in everybody else's client keeps pointing at 0.5.0.

**What this build fixes:** no Rocket League match was ever recorded, and the
settings screen blamed your player name for it.

The client expected the game to say which playlist a match was played in. The
game never does: that field does not exist in Rocket League's statistics
protocol. Read as missing, it came out as the identifier of free play, so every
single match was refused as training before your name was even looked at. Then
the settings screen showed the "your name matched nobody" warning for any
refusal, which is why it could list your own name while claiming not to find it.

Training is now told apart from a real match with something the game actually
sends: a match has at least one player on the other team. The name warning only
appears when your name is really the problem; any other refusal is written to
the log with its actual reason.

## 0.6.0-beta.2

**Still a beta of 0.6.0, for one tester.** Published as a pre-release, so the
update indicator in everybody else's client keeps pointing at 0.5.0.

**What this build fixes:** the first beta could fail without saying anything at
all. It tracked nothing, and neither the screen nor the log could tell you which
of four different things had gone wrong. No new tracking features here, only the
ability to see what is happening.

The Rocket League section of the settings now shows one line of plain status,
refreshed while you play:

- *Rocket League n'est pas lancé.* The tracker is on, but the game is not
  running.
- *En attente de la socket du jeu.* The tracker is watching and the game is
  running, but the game is not answering. Almost always because the game was
  already open when you enabled tracking: it only reads its configuration when
  it starts, so restart it. If another Rocket League tracker is running on this
  machine, it may also be holding the socket.
- *Connecté à Rocket League, mais le jeu n'envoie rien.* Connected, but nothing
  is coming through. Usually because you are sitting in a menu: the socket only
  speaks during a match.
- *Connecté à Rocket League, N messages reçus.* A number that climbs means the
  socket, the frame splitting and the decoding all work.

The log also names, once each, any event the game sends that this client does
not handle. If a game update ever renames the start or the end of a match, that
line is the only place it would show.

Your player name is never written to the log. The log records that one is set,
not what it is.

## 0.6.0-beta.1

**A beta of 0.6.0, for one tester.** This build is not offered to anyone else:
it is published as a pre-release, so the update indicator in everybody's client
keeps pointing at 0.5.0.

**New in this version:** KFIRE records your Rocket League matches. The game has
no player API, so the client reads the statistics socket the game opens on your
own machine, and sends nothing but a summary: the playlist, the result, both
team scores, and your own goals, assists, saves, shots, score and demolitions.
While you play, it also shows the live score on the guild portal, which is
broadcast and never stored anywhere.

The game must be told to open that socket, so the client writes one block into
a file in its install directory. It shows you the exact path and the exact
contents before you agree, and turning the tracking off takes the block back
out. **The game only reads that file when it starts**, so restart Rocket League
after enabling it.

Rocket League does not say which of the players in a match is you, so you have
to type your in-game name in the settings. That name never leaves your machine:
it only picks your row out of the scoresheet. If it matches nobody, the settings
screen shows you the names the game actually used, so you can copy the right one.

The other players in a match, team-mates and opponents alike, are named in what
the game sends. None of them ever leaves your machine, and the server has no
column that could hold a name either.

## 0.5.0

**New in this version:** KFIRE now records your Hearthstone matches. The game
has no player API, so the client reads the game's own logs on your machine and
sends nothing but a summary: the mode, the result, the number of turns, your
finishing place and the hero you played.

Your opponent's name and the cards played NEVER leave your machine. They are in
the log, and the client deliberately does not carry them; the server has no
column that could hold them either.

Tracking is off until you turn it on. Hearthstone only writes detailed logs when
a configuration file exists, and KFIRE shows you the exact path and the exact
contents before writing it. Turning tracking off removes the file again.

Battlegrounds only reports a finishing place, never a rating: the rating appears
nowhere in the game's logs, so KFIRE measures standing by average placement and
top-four rate instead.

Windows and macOS only, Hearthstone having no native Linux client.

## 0.4.0

**New in this version:** KFIRE detects a lot more games. Titles whose binary has
a generic name (`game.exe`, `hl2.exe` and friends) used to be invisible because
that name could belong to any of hundreds of games; KFIRE now recognizes them by
their install folder as well. That covers around 470 games, among them
Counter-Strike: Source, Day of Defeat: Source, Alien: Isolation, Football
Manager, Total War: Warhammer and DRAGON BALL GEKISHIN SQUADRA. Install paths
are read and compared on your machine only: KFIRE still reports nothing but the
game itself.
