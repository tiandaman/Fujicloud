// What each setting and view does, in plain words, with an example: shown
// in the ⓘ beside it (see Help.svelte), or as a hover in the sidebar.

export interface HelpText {
  text: string;
  example?: string;
}

export const help = {
  library: {
    text: 'The folders on this computer whose photos Fujicloud shows. Photos stay where they are: nothing is moved. To share them with other computers, set a network drive below: they\'re uploaded there, into a folder for this computer.',
    example: 'D:\\Photos on this computer, uploaded to \\\\NAS\\Photos\\DESKTOP.',
  },
  network: {
    text: 'A folder on a network drive (a NAS, a home server, a router with a USB drive) that every computer shares photos through. Each computer uploads its library into a folder of its own there, named after it, with the same folders inside. Photos deleted here go to the trash there too. Use the same network folder on every computer.',
    example: 'The shared computer uploads its Wedding folder to \\\\NAS\\Photos\\Shared PC\\Wedding.',
  },
  networkName: {
    text: 'The name of this computer\'s folder on the network drive. It\'s the computer\'s own name unless you give it another; each computer needs a different one.',
    example: 'Shared PC, or Alex\'s laptop.',
  },
  inboxes: {
    text: 'Folders where new photos land before they belong to the library. Fujicloud watches them and copies each new photo into the library, into a folder named after the inbox (keeping the folders inside it).',
    example: 'Copy a card into C:\\Camera import: a minute later the photos are in the library under 2026\\2026-12-05, and on every PC that shares it.',
  },
  inboxCleanup: {
    text: 'After a photo is safely in the library (checked byte for byte), move the inbox copy to the Recycle Bin so the inbox doesn\'t fill up. Never for iCloud, where deleting would delete from the phone too.',
    example: 'The card\'s 300 photos are copied to the library, then the 300 in C:\\Camera import go to the Recycle Bin.',
  },
  importTo: {
    text: 'Which library folder new photos from the inboxes are copied into. With a library on a network drive, pick that folder so every PC gets them.',
    example: '\\\\NAS\\Photos, or D:\\Photos for a library on this PC only.',
  },
  dateFolders: {
    text: 'Off, photos copied from an inbox keep its folders: a folder named after the inbox, with the same folders inside. On, they\'re sorted into a folder for each day they were taken instead. Either way, Fujicloud shows and groups them by date.',
    example: 'Off: photos-1_of_2\\Bridal Party\\0G2A4830.jpg. On: 2024\\2024-10-12\\0G2A4830.jpg.',
  },
  parallel: {
    text: 'How many photos are copied to the library at the same time while importing. Higher is usually faster over a network; too high on Wi-Fi just makes the copies compete. Only affects importing. The biggest speed-up is a network cable: a drive and a PC both on Wi-Fi share one radio, so each gets half of it at best.',
    example: 'About 4 on Wi-Fi, 6 to 8 on a wired PC.',
  },
  thorough: {
    text: 'Every photo copied (into the library or the backup) is read back over the network and compared with the original, byte for byte. Off, each copy is checked by its size and its first and last parts, which catches a copy that was cut short or not written, at a fraction of the reading. Either way, an inbox photo is only moved to the Recycle Bin after a full comparison, and the backup is read back in full every month.',
    example: 'On Wi-Fi, 300 photos take about half as long with this off.',
  },
  backup: {
    text: 'A second, separate folder that Fujicloud copies the whole library into and checks every month. Nobody works in it, and nothing is ever deleted from it, so a photo deleted or spoiled in the library is still here. Needs its own folder beside the library, not inside it. Turn it on on one PC only.',
    example: 'Library \\\\NAS\\Photos, backup \\\\NAS\\Fujicloud Backup beside it. A backup on a second drive also survives the first one failing.',
  },
  editor: {
    text: 'The program Edit opens photos in. Photoshop is found by itself; set this only to use another one.',
    example: 'C:\\Program Files\\Affinity\\Photo 2\\Photo.exe',
  },
  editRaw: {
    text: 'When a photo was shot as RAW and JPEG, Edit opens the RAW (in Camera Raw) instead of the JPEG, for the most detail to work with.',
    example: 'DSCF0042.RAF opens in Camera Raw rather than DSCF0042.JPG in Photoshop.',
  },
  sidecars: {
    text: 'Saves stars, picks, labels, favourites, albums and names in a small .xmp file next to each photo. That\'s how the other PCs (and Lightroom or Bridge) see them. Leave it on when PCs share a library.',
    example: 'You give DSCF0042.RAF 5 stars on the laptop: DSCF0042.xmp is saved beside it in the shared library, and the desktop shows 5 stars.',
  },
  review: {
    text: 'When another PC changed stars, picks, labels, albums or deleted photos, show what changed and let you accept or decline each one, instead of accepting it all straight away.',
    example: 'Laptop 2 deleted 10 photos and rated 40: the desktop asks before deleting or re-rating anything.',
  },
  background: {
    text: 'Closing the window leaves Fujicloud running by the clock, so importing, syncing, backing up and analysing carry on. It runs light: the window is closed for real (it\'s most of the memory), Windows is told it\'s background work so it never slows anything else, and the analysis models leave memory when idle. If something serious needs you (the library out of reach with photos waiting, damaged photos, no backup for days), a Windows notification says so. Click the icon to open; right-click it to quit.',
    example: 'Close it on the desktop at night: photos added from a laptop are backed up and analysed by morning, and if the network drive was off, a notification says so.',
  },
  updates: {
    text: 'Fujicloud checks GitHub for a new version a few minutes after it starts and every 6 hours. A new version downloads in the background and is only installed if it carries Fujicloud\'s signature. Your library, settings and photos are left as they are.',
    example: 'Close the window on every PC at night: by morning each one has installed the new version and is running again by the clock.',
  },
  models: {
    text: 'How big the models that look at your photos are. Bigger is more accurate but slower and a bigger download. It\'s chosen from this PC\'s processor, memory and graphics card.',
    example: 'A laptop without a graphics card is best on Standard; a desktop with an NVIDIA card can use Best.',
  },
  smart: {
    text: 'Lets you search by what\'s in a photo, in your own words, and finds near-identical copies. Each photo is looked at once, on this PC: nothing is sent anywhere.',
    example: 'Search “dog on the beach at sunset” or “birthday cake”.',
  },
  gpu: {
    text: 'Uses the graphics card for looking at photos, which is many times faster. How much goes there depends on the card: one with 4 GB or more of its own memory takes smart search, faces and pets; a smaller one takes smart search and pets; graphics built into the processor take smart search. Reading text always stays on the processor. If the card can\'t start a model, that analysis carries on on the processor. Turn it off if the card is needed for something else (a game, video editing).',
    example: '10,000 photos: about 5 minutes on an RTX graphics card, closer to an hour without.',
  },
  faces: {
    text: 'Finds faces and groups each person\'s photos. Name a group once and every photo of them, new ones too, is filed under the name. Done on this PC; no face leaves it.',
    example: 'Name one group “Alex”: People → Alex shows every photo Alex is in.',
  },
  pets: {
    text: 'Finds cats and dogs and tells your pets apart, so each one\'s photos are together. Name a pet once; it learns from every name and correction.',
    example: 'Name the orange cat “Milo”: new photos of Milo are filed under Milo.',
  },
  text: {
    text: 'Reads the writing in photos (signs, menus, labels, screenshots) so you can search for it. Done on this PC.',
    example: 'Search “Halifax” to find the photo of the ferry sign.',
  },
  cache: {
    text: 'Small copies of every photo kept on this PC so the grid scrolls fast and photos still browse when the network drive is off. Safe to rebuild; your photos aren\'t touched.',
    example: 'With the network drive switched off, the whole library still shows; only full-size originals wait for it.',
  },
} satisfies Record<string, HelpText>;

/** For the sidebar's views: a hover saying what each one shows. */
export const viewHelp: Record<string, string> = {
  all: 'Every photo in every library folder, once, sorted by the date it was taken. A RAW with its JPEG, or a Live Photo with its movie, is one photo. E.g. a photo taken in 2019 and copied in today goes under 2019; Recently Added shows it at the top.',
  recent: 'Photos that arrived in the last week, newest arrivals first. Watch it to see photos coming in from other PCs. E.g. a card copied in on the laptop shows here on the desktop within seconds.',
  favorites: 'Photos you marked with the heart (press . or click ♡).',
  movies: 'Every movie in the library, by the date it was filmed. A Live Photo\'s short movie stays with its picture and isn\'t listed here. E.g. a birthday video from the phone.',
  map: 'Photos on a map, by where they were taken.',
  picks: 'Photos you picked (press P): the ones worth keeping or sharing.',
  rated: 'Photos with at least one star.',
  rejected: 'Photos you rejected (press X). Hidden everywhere else; delete them all from here when you\'re sure.',
  duplicates: 'The same photo saved more than once. Keep the one marked KEEP and delete the rest, one group or all at once. E.g. a photo imported twice, or saved again smaller for the web.',
  cleanup: 'Photos that are probably useless: black, blank, blown-out or blurred. Look through them, then delete or keep. E.g. a shot taken by accident inside a pocket.',
  trash: 'Photos deleted from a library on a network drive, kept so they can be brought back. Photos deleted from this PC\'s own disk go to the Recycle Bin instead.',
};

export const splitHelp = {
  smartSearch: {
    text: 'Where smart search looks at photos: the graphics card when there is one, else a share of the processors.',
    example: 'On a laptop without a graphics card: 1 processor while faces, pets and text run too, all 3 spare ones when it runs alone.',
  },
  faces: {
    text: 'Where faces are looked for. Faces get twice the processors of the others: two models, and photos of people give them the most to do. On a PC with many processors, several photos are looked at at once.',
    example: 'On a 32-thread desktop: 2 photos at once, 5 processors each.',
  },
  pets: {
    text: 'Where pets are looked for: the graphics card if it has room, else a share of the processors.',
    example: 'On a PC with a 2 GB graphics card, pets go to the card and faces stay on the processor.',
  },
  text: {
    text: 'Where the writing in photos is read. Always on the processor: its small models handle the graphics card poorly. With processors to spare, several photos are read at once.',
    example: 'On a gaming laptop the card takes the rest, so reading text gets the processors: 3 photos at once.',
  },
} satisfies Record<string, HelpText>;
