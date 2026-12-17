// people strings (English source): who holds each ministry, the person page, the Cabinet table and "Ministers over time".
// Person names and printed titles are data: they never come from here (they go through <L>). si and ta mirror this file exactly.
const people = {
  loading: 'Loading',
  tryAgain: 'Try again',

  // the one line that says who is in charge of a ministry, in every state
  holder: {
    since: 'Minister since {{date}}',
    actingSince: 'Acting since {{date}}',
    heldBy: 'The President holds this ministry',
    noneNamed: 'No minister named',
    noneNamedNote: 'in the gazettes we hold',
    vacantSince: 'No minister since {{date}}',
    lastWas: 'The last minister was <1>{{name}}</1>',
    noSuccessor: 'No successor has been gazetted',
    multiple_one: '{{n}} name on record',
    multiple_other: '{{n}} names on record',
    notCovered: 'Ministers are recorded from {{date}}',
    notCoveredNoDate: 'Ministers are not recorded for this date',
    none: {
      infoLabel: 'Why is no minister named?',
      why: 'No appointment gazette that we hold names a minister for this ministry on this day. That can mean the President kept it, or that we have not read the gazette yet.',
      tell: 'Tell us which gazette',
    },
  },

  mark: {
    word: { acting: 'Acting', contested: 'Contested', review: 'Needs review' },
    note: {
      acting: 'Stood in for the office holder. Acting appointments are printed in the gazette like any other.',
      contested: 'The gazette says this, and a court later ruled on it. Both are linked.',
      review: 'Read from the gazette by software. A person has not checked it yet. Open the gazette before you rely on it.',
    },
  },

  basis: {
    elected: 'Elected',
    elected_by_parliament: 'Elected by Parliament',
    appointed: 'Appointed by the President',
    acting: 'Acting',
    succession: 'Took office by succession',
  },
  ending: {
    none: 'still in office',
    term_end: 'term ended',
    resigned: 'resigned',
    removed: 'removed from office',
    dissolved: 'Parliament was dissolved',
    died: 'died in office',
    replaced: 'replaced',
    restructured: 'the ministry was reorganised',
    annulled: 'set aside by the Supreme Court',
  },
  kind: {
    head_of_state: 'President',
    head_of_government: 'Prime Minister',
    speaker: 'Speaker',
    cabinet_minister: 'Cabinet minister',
    non_cabinet_minister: 'Minister (not in the Cabinet)',
    state_minister: 'State minister',
    deputy_minister: 'Deputy minister',
    ministry_secretary: 'Secretary',
    other: 'Other office',
  },

  duration: {
    years_one: '{{n}} year',
    years_other: '{{n}} years',
    months_one: '{{n}} month',
    months_other: '{{n}} months',
    days_one: '{{n}} day',
    days_other: '{{n}} days',
    pair: '{{first}} {{second}}',
  },

  ledger: {
    now: 'now',
    began: 'Began',
    ended: 'Ended',
    noGazette: 'No gazette for this start',
    contested: 'The gazette records this appointment. A court later ruled on the events around it.',
    courtRuling: 'Court ruling',
  },
  places: {
    title: 'Offices of a place',
    note: 'Provincial offices this person held, as the Presidential Secretariat gazettes print them.',
    startUnknown: 'start not in the archive',
    office: { governor: 'Governor', chief_secretary: 'Chief Secretary' },
  },
  gap: {
    minister: 'No minister on record for {{duration}}',
    other: 'No {{office}} on record for {{duration}}',
  },
  strip: {
    legend: { label: 'Key to the bars', acting: 'Acting', contested: 'Contested', review: 'Needs review', gap: 'Nobody on record' },
  },

  node: {
    president: 'the President',
    acting: 'acting',
    vacant: 'No minister',
    label: '{{label}}. Minister: {{holder}}',
  },
  card: {
    withDeputies: '{{footer}} · {{deputies}}',
    deputies_one: '{{n}} deputy minister',
    deputies_other: '{{n}} deputy ministers',
  },
  search: {
    region: 'Ministers matching your search',
    summary_one: '{{n}} minister matches “{{q}}”',
    summary_other: '{{n}} ministers match “{{q}}”',
    is: 'is {{office}}.',
  },
  panel: { deputies: 'Deputy ministers', state: 'State ministers' },

  cabinet: {
    title: 'Who is in the Cabinet on this day?',
    note: 'One row per ministry, in the gazette’s order. A name appears only where a gazette prints it.',
    caption: 'Ministers on {{date}}, one row per ministry',
    col: { seq: '#', ministry: 'Ministry', minister: 'Minister', since: 'Since', proof: 'Proof' },
    since: 'since {{date}}',
    deputies: 'Deputy ministers',
    state: 'State ministers',
    unmatchedNote: 'The gazette names these people under a title that matches no ministry in force on this day, so we do not place them under one.',
    unmatchedDeputies: 'Deputy ministers not matched to a ministry',
    unmatchedState: 'State ministers not matched to a ministry',
    node: {
      all_one: 'The ministry has a minister named',
      all_other: 'Every ministry has a minister named',
      some: '{{named}} ministers named, {{without}} ministries without',
      tip: 'Go to the table of ministers',
    },
  },

  // the ministry sheet's People tab
  sheet: {
    noneNamed: 'None named',
    onDate: 'On {{date}}',
    minister: 'Minister',
    deputies: 'Deputy ministers',
    state: 'State ministers',
    nonCabinet: 'Ministers outside the Cabinet',
    secretary: 'Secretary',
    overTime: 'Ministers of {{title}} over time',
    openChart: 'Open chart',
    failed: 'The earlier ministers could not be loaded.',
    noHistory: 'We have no appointment gazettes for this subject yet.',
    overTimeList: 'Ministers of this subject, newest first',
    showFewer: 'Show fewer',
    showEarlier_one: 'Show {{n}} earlier',
    showEarlier_other: 'Show {{n}} earlier',
  },
  sentence: {
    known: {
      has: '<1>{{name}}</1> has been {{office}} since {{date}}.',
      had: '<1>{{name}}</1> had been {{office}} since {{date}}.',
    },
    acting: {
      has: '<1>{{name}}</1> has been acting {{office}} since {{date}}.',
      had: '<1>{{name}}</1> had been acting {{office}} since {{date}}.',
    },
    unchecked: 'This has not been checked by a person yet.',
    president: 'The President holds this ministry.',
    vacant: 'The last minister, <1>{{name}}</1>, left on {{date}}. No successor has been gazetted.',
    vacantNoName: 'The last minister has left. No successor has been gazetted.',
    multiple: 'Two gazettes name a minister for the same day. One of them is likely superseded. We show both until a person has checked.',
    none: 'The gazettes we hold name no minister for this ministry on {{date}}. That can mean the President kept it, or that we have not read the gazette yet.',
    notCovered: 'Ministers are recorded only from a later date.',
  },

  // the person page
  person: {
    docTitle: '{{name}} · offices held · Lanka Data Layer',
    breadcrumb: 'Where you are',
    government: 'Government',
    people: 'People',
    sample: 'The live API does not serve this yet: this is bundled sample data, based on the real gazettes',
    notFound: {
      title: 'We have no page for this name.',
      body: 'Person pages exist only for people who held a public office printed in the Gazette.',
      go: 'Go to the Government page',
    },
    failure: { title: 'This page could not be loaded', fallback: 'Something went wrong.' },
    now: {
      one: '<1/> since {{date}}.',
      many_other: 'Holds {{n}} offices today:',
      since: 'since {{date}}',
    },
    last: 'Last held office: <1/>, until {{date}}.',
    aliases: 'Also printed as:',
    count_one: '{{n}} office on record',
    count_other: '{{n}} offices on record',
    firstGazetted: 'first gazetted {{date}}',
    offices: {
      title: 'Which offices has this person held?',
      view: 'How to show the offices',
      strip: 'Strip',
      list: 'List',
      region: 'Offices on a time axis. Use the arrow keys to move along it.',
      ledger: 'Offices held, newest first',
    },
  },
  about: {
    title: 'About this page',
    body: 'Only public offices printed in the Gazette are listed here. We hold no private details about anyone.',
    photo: 'Photo: {{credit}}. Shown in greyscale.',
    photoOfficial: 'Photo: <1>Parliament of Sri Lanka</1>. © Parliament of Sri Lanka, all rights reserved; no reuse licence is stated. Shown as the official portrait of a public office holder, in greyscale.',
    report: 'Report a mistake',
    request: 'Ask for a change or removal',
  },

  // "Ministers over time" (Over time tab)
  ministers: {
    title: 'Who has been minister of this subject?',
    note: 'Pick a subject. Ministries are renamed and merged, so we follow the subject through each name. Each bar is one appointment.',
    view: 'How to show the ministers',
    chart: 'Chart',
    list: 'List',
    failed: 'The ministers could not be loaded',
    subject: 'Subject',
    picker: {
      current: 'In the current Cabinet',
      earlier: 'Earlier only',
      search: 'Search subjects',
      empty: 'No subject matches.',
      names_one: '{{n}} printed name',
      names_other: '{{n}} printed names',
    },
    titles: 'Ministry as printed',
    empty: 'We have no appointment gazettes for this subject yet.',
    recordedFrom: 'Ministers are recorded from {{date}}.',
    region: 'Ministers of {{title}} on a time axis. Use the arrow keys to move along it.',
    listLabel: 'Ministers of {{title}}, newest first',
    stats: {
      people_one: '{{n}} minister in {{span}}',
      people_other: '{{n}} ministers in {{span}}',
      longest: 'longest: {{name}}, {{duration}}',
      gaps_one: '{{n}} gap of {{total}}',
      gaps_other: '{{n}} gaps, {{total}} in all',
      noGaps: 'no gaps',
    },
  },
}

export default people
