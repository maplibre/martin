import debounce from 'debounce';
import { useState } from 'react';
import { type DateRange, DayPicker } from 'react-day-picker';
import 'react-day-picker/dist/style.css';

import { DEC, JAN } from '../../../config/constants';
import AvgTime from './AvgTime';
import Container from './Container';
import DayPickerContainer from './DayPicker';
import Input from './Input';
import Layers from './Layers';
import Range from './Range';
import Separator from './Separator';
import TimePicker from './TimePicker';

interface FiltersProps {
  visibleLayer: string;
  toggleLayer: (layer: string) => void;
  range: DateRange;
  hour: number;
  changeRangeFilter: (value: DateRange) => void;
  changeHourFilter: (value: number) => void;
}

const Filters: React.FC<FiltersProps> = ({
  visibleLayer,
  toggleLayer,
  range,
  hour,
  changeRangeFilter,
  changeHourFilter,
}) => {
  const [isDayPickerEnabled, setIsDayPickerEnabled] = useState(true);

  const debouncedHourChangeFilter = debounce(
    (value: string) => changeHourFilter(Number.parseInt(value, 10)),
    300,
  );

  const isAvgHour = hour === -1;

  return (
    <Container>
      <Layers toggleLayer={toggleLayer} visibleLayer={visibleLayer} />
      <Separator />
      <Range
        onClick={() => setIsDayPickerEnabled((prev) => !prev)}
      >{`${range.from.toLocaleDateString()} - ${range.to.toLocaleDateString()}`}</Range>
      {isDayPickerEnabled ? (
        <DayPickerContainer>
          <DayPicker
            defaultMonth={JAN}
            endMonth={DEC}
            mode="range"
            modifiers={range}
            numberOfMonths={1}
            onSelect={changeRangeFilter}
            selected={range}
            startMonth={JAN}
            style={{ height: '290px' }}
          />
        </DayPickerContainer>
      ) : null}
      <TimePicker>
        <AvgTime $isEnabled={isAvgHour} onClick={() => changeHourFilter(-1)}>
          AVG
        </AvgTime>
        <Input
          max="23"
          min="0"
          onChange={(e: React.ChangeEvent<HTMLInputElement>) =>
            debouncedHourChangeFilter(e.target.value)
          }
          step="1"
          type="range"
          value={hour}
        />
        {!isAvgHour && <div style={{ color: '#DADFEE', fontWeight: 'bold' }}>{`${hour}:00`}</div>}
      </TimePicker>
    </Container>
  );
};

export default Filters;
